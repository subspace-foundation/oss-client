"""Generation services the ship kit can ask for a model or a sprite.

One small module per service, each with the same shape:

    NAME        "meshy"
    KIND        "3d" (returns GLB files) or "2d" (returns RGBA sprites)
    KEY_ENV     the environment variable holding the API key, or None (a
                service on your own machine)
    PAID        True when a call costs money
    COST        one line on what a call costs, shown before you agree to pay
    generate(prompt, out_glb, options) -> out_glb            (3d)
    resume(task_id, out_glb) -> out_glb                      (3d, paid services)
    draw_*(prompt, ...) -> list of uint8 (h, w, 4) arrays    (2d)

Rules every adapter keeps:

- The key is read from its environment variable and nowhere else: never a
  command-line option, never a file in this repository. It is never printed,
  logged or put in an error message, and neither are signed download links.
- A paid call happens only when the caller passed `paid=True` (the kit's
  `--paid` flag). `require_paid` stops before any request otherwise.
- Only https, to hosts that are not this machine or a private network. The
  one exception is a model server on this machine (Hunyuan3D), which the
  adapter asks for with `local=True`. Every redirect is checked the same
  way, and the key is dropped when a redirect leaves the original host.
- Nothing is overwritten: files are created new, and a run that would
  replace an existing file stops before it starts.
- Status checks of a paid task are retried with backoff when the network or
  the service hiccups, and a final failure names the task so it can be
  resumed (`--resume`) without paying again. A paid task is never created
  twice by a retry.

Plain Python (urllib, json), no extra packages: it runs in Blender's Python
as well as your own.
"""
import importlib
import ipaddress
import json
import os
import socket
import time
import urllib.error
import urllib.parse
import urllib.request

NAMES = ("meshy", "tripo", "hunyuan", "pixellab")

# Most bytes a download may have (a textured GLB is usually 2-30 MB).
MAX_DOWNLOAD = 200 * 1024 * 1024
CHUNK = 1024 * 1024
USER_AGENT = "open-subspace-ship-kit/1"

# Seconds between status checks, and the first retry wait (doubling up to
# 60 s); the tests set POLL_SECONDS to 0.
POLL_SECONDS = 5.0
RETRIES = 6

# Tests only: lets the services' addresses be a fake server on this machine.
# Never set by the kit itself.
ALLOW_LOCAL_FOR_TESTS = False


class ProviderError(RuntimeError):
    """Something a person can act on: missing key, refused, timed out."""


class TransientError(ProviderError):
    """A failure worth retrying: network trouble, HTTP 429 or 5xx."""


class TaskFailed(ProviderError):
    """The service says the task itself failed: resuming won't help."""


def get(name):
    """The adapter module for a service name."""
    if name not in NAMES:
        raise ProviderError(f"unknown service {name!r}; choose one of: {', '.join(NAMES)}")
    return importlib.import_module(f"{__name__}.{name}")


def api_key(name, env):
    """A service's key from its environment variable `env` (None if env is None)."""
    if not env:
        return None
    key = os.environ.get(env, "").strip()
    if not key:
        raise ProviderError(
            f"{name} needs an API key in the environment variable {env} "
            f"(for example: export {env}=...). Never put the key in a file "
            f"in this repository.")
    return key


def require_paid(provider, paid, calls=1):
    """Stops before any request unless the caller opted in to paying."""
    if provider.PAID and not paid:
        raise ProviderError(
            f"{provider.NAME} charges for every call ({provider.COST}); this would make "
            f"{calls} call(s). Add --paid to go ahead. Nothing was sent.")


# --- addresses ------------------------------------------------------------------


def _host(host):
    """A host name as the address check sees it: lower case, no brackets, no
    trailing dot ("localhost." is localhost)."""
    return (host or "").strip("[]").lower().rstrip(".")


def _odd_number(host):
    """A host the OS would read as an IPv4 address although it isn't in the
    usual dotted form: 2130706433, 0x7f.1, 127.1, 017.0.0.1. Refused outright."""
    try:
        socket.inet_aton(host)
    except (OSError, ValueError, UnicodeError):
        return False
    try:
        ipaddress.ip_address(host)
        return False
    except ValueError:
        return True


def _ip_is_local(ip):
    """Not a public internet address: loopback, private, link-local, shared
    (100.64.0.0/10), reserved, unspecified or multicast."""
    if ip.version == 6 and ip.ipv4_mapped:
        ip = ip.ipv4_mapped
    return (not ip.is_global or ip.is_loopback or ip.is_private or ip.is_link_local
            or ip.is_reserved or ip.is_unspecified or ip.is_multicast
            or ip in SHARED)


SHARED = ipaddress.ip_network("100.64.0.0/10")

# How names are looked up; the tests replace it so they need no DNS.
RESOLVE = socket.getaddrinfo


def _resolves_local(host, port):
    """Looks the name up; True if any address it gives is not public."""
    try:
        infos = RESOLVE(host, port, 0, socket.SOCK_STREAM)
    except (OSError, UnicodeError) as e:
        raise TransientError(f"could not look up {host}: {e}") from None
    for info in infos:
        try:
            if _ip_is_local(ipaddress.ip_address(info[4][0].split("%")[0])):
                return True
        except ValueError:
            return True
    return not infos


def _is_local(host, port=443):
    """This machine or a non-public network: by name, by literal address in
    any form the OS accepts, or by what the name resolves to."""
    host = _host(host)
    if not host or host == "localhost" or host.endswith(".localhost") or _odd_number(host):
        return True
    try:
        return _ip_is_local(ipaddress.ip_address(host))
    except ValueError:
        pass
    return _resolves_local(host, port)


def _is_loopback_literal(host):
    host = _host(host)
    if host == "localhost":
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


def check_url(url, local=False):
    """https to a public host (checked again, including a DNS lookup, on
    every redirect). With `local=True` (a model server on this machine),
    plain http to 127.0.0.1, ::1 or localhost is allowed instead, and nothing
    else. Note: the connection is not pinned to the address looked up here,
    so a name whose DNS answer changes between the check and the connection
    (DNS rebinding) is not caught."""
    parts = urllib.parse.urlsplit(url)
    host = parts.hostname or ""
    try:
        port = parts.port
    except ValueError:
        raise ProviderError("refusing an address with a bad port") from None
    if local or ALLOW_LOCAL_FOR_TESTS:
        if parts.scheme in ("http", "https") and _is_loopback_literal(host):
            return url
        if local:
            raise ProviderError("a local model server must be on this machine "
                                "(127.0.0.1 or localhost)")
    if parts.scheme == "https" and host and not _is_local(host, port or 443):
        return url
    raise ProviderError("refusing an address that is not https to a public host")


class _Redirects(urllib.request.HTTPRedirectHandler):
    """Follows a redirect only to an address check_url allows, and never
    carries the key to another host."""

    def __init__(self, local):
        super().__init__()
        self.local = local

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        check_url(newurl, self.local)
        new = super().redirect_request(req, fp, code, msg, headers, newurl)
        if new is not None and (urllib.parse.urlsplit(newurl).netloc.lower()
                                != urllib.parse.urlsplit(req.full_url).netloc.lower()):
            for k in [k for k in new.headers if k.lower() == "authorization"]:
                del new.headers[k]
            new.unredirected_hdrs.pop("Authorization", None)
        return new


def _open(req, timeout, local=False):
    opener = urllib.request.build_opener(_Redirects(local))
    return opener.open(req, timeout=timeout)


def _request(method, url, key=None, body=None, local=False, raw=None, content_type=None):
    headers = {"User-Agent": USER_AGENT, "Accept": "application/json"}
    data = raw
    if key:
        headers["Authorization"] = f"Bearer {key}"
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        content_type = "application/json"
    if content_type:
        headers["Content-Type"] = content_type
    return urllib.request.Request(check_url(url, local), data=data, headers=headers,
                                  method=method)


# --- requests -------------------------------------------------------------------


def http_json(method, url, key=None, body=None, timeout=60, service="the service", local=False):
    """Sends a JSON request and returns the parsed JSON answer. Network
    trouble, 429 and 5xx raise TransientError."""
    try:
        with _open(_request(method, url, key, body, local), timeout, local) as r:
            return json.loads(r.read(4 * 1024 * 1024).decode("utf-8") or "null")
    except urllib.error.HTTPError as e:
        with e:
            kind = TransientError if e.code == 429 or e.code >= 500 else ProviderError
            raise kind(_http_message(service, e.code, e)) from None
    except ProviderError:
        raise
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        reason = getattr(e, "reason", e)
        raise TransientError(f"could not reach {service}: {reason}") from None
    except ValueError:
        raise ProviderError(f"{service} sent an answer that is not JSON") from None


def _http_message(service, code, err):
    known = {
        401: "the API key was refused (check the environment variable)",
        402: "the account is out of credits",
        403: "the API key is not allowed to do this",
        404: "not found",
        429: "too many requests or tasks at once; try again in a minute",
    }
    detail = known.get(code)
    if detail is None:
        # The service's own message, if it sent one (never echoes our key).
        try:
            body = json.loads(err.read(64 * 1024).decode("utf-8"))
            detail = str(body.get("message") or body.get("detail") or body.get("error") or "")[:200]
        except Exception:
            detail = ""
    return f"{service} answered HTTP {code}" + (f": {detail}" if detail else "")


def refuse_existing(*paths):
    """Stops when any of `paths` exists: the kit never replaces your files."""
    there = [p for p in paths if os.path.exists(p)]
    if there:
        raise ProviderError(
            f"{there[0]} already exists; choose another --out or move it away "
            f"(the kit doesn't overwrite)")


def save_response(resp, path, service, magic=None):
    """Streams an HTTP response into a new file at `path` (at most
    MAX_DOWNLOAD bytes; never replaces a file). A partial file is removed."""
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    try:
        f = open(path, "xb")
    except FileExistsError:
        raise ProviderError(f"{path} already exists; the kit doesn't overwrite") from None
    ok = False
    try:
        with f:
            total, first = 0, True
            while True:
                chunk = resp.read(CHUNK)
                if not chunk:
                    break
                if first and magic and not chunk[: len(magic)] == magic[: len(chunk)]:
                    raise ProviderError(f"{service} sent a file that is not the expected format")
                first = False
                total += len(chunk)
                if total > MAX_DOWNLOAD:
                    raise ProviderError(f"the file from {service} is over "
                                        f"{MAX_DOWNLOAD // 2**20} MB")
                f.write(chunk)
            if magic and total < len(magic):
                raise ProviderError(f"{service} sent a file that is not the expected format")
        ok = True
    finally:
        if not ok:
            try:
                os.remove(path)
            except OSError:
                pass
    return path


def download(url, path, service="the service", magic=None):
    """Saves a link a service returned (https to a public host only) into a
    new file. The link itself is never printed: services sign them."""
    try:
        with _open(_request("GET", url), 300) as r:
            return save_response(r, path, service, magic)
    except urllib.error.HTTPError as e:
        with e:
            kind = TransientError if e.code == 429 or e.code >= 500 else ProviderError
            raise kind(f"downloading from {service} failed: HTTP {e.code}") from None
    except ProviderError:
        raise
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        raise TransientError(
            f"downloading from {service} failed: {getattr(e, 'reason', e)}") from None


def retrying(fn, service, log=print, tries=None):
    """Calls fn(), retrying TransientError with doubling waits (from
    POLL_SECONDS up to 60 s). Only for calls that are safe to repeat."""
    tries = tries or RETRIES
    wait = POLL_SECONDS
    for attempt in range(1, tries + 1):
        try:
            return fn()
        except TransientError as e:
            if attempt == tries:
                raise
            log(f"{service}: {e}; trying again ({attempt}/{tries - 1})")
            time.sleep(wait)
            wait = min(60.0, max(wait * 2, 1.0) if wait else 0.0)


def poll(check, service, limit=600, log=print):
    """Calls check() until it returns something other than None, waiting
    POLL_SECONDS between calls, for at most `limit` seconds. Transient
    failures of a check are retried."""
    deadline = time.monotonic() + limit
    last = None
    while True:
        result, progress = retrying(check, service, log)
        if result is not None:
            return result
        if progress is not None and progress != last:
            log(f"{service}: {progress}%")
            last = progress
        if time.monotonic() > deadline:
            raise TransientError(f"{service} took longer than {limit // 60} minutes")
        time.sleep(POLL_SECONDS)


def resumable(service, task_id, fn):
    """Runs fn() (the waiting and downloading of a paid task); if it fails,
    the error says how to pick the task up again without paying twice."""
    try:
        return fn()
    except TaskFailed:
        raise
    except ProviderError as e:
        raise ProviderError(
            f"{e}. The model was paid for as task {task_id}: get it later with "
            f"--provider {service} --resume {task_id}") from None


GLB_MAGIC = b"glTF"
