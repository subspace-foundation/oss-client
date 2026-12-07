"""Generation services the ship kit can ask for a model or a sprite.

One small module per service, each with the same shape:

    NAME        "meshy"
    KIND        "3d" (returns GLB files) or "2d" (returns RGBA sprites)
    KEY_ENV     the environment variable holding the API key, or None (a
                service on your own machine)
    PAID        True when a call costs money
    COST        one line on what a call costs, shown before you agree to pay
    generate(prompt, out_glb, options) -> out_glb            (3d)
    draw(prompt, options) -> list of uint8 (h, w, 4) arrays  (2d)

Rules every adapter keeps:

- The key is read from its environment variable and nowhere else: never a
  command-line option, never a file in this repository. It is never printed,
  logged or put in an error message, and neither are signed download links.
- A paid call happens only when the caller passed `paid=True` (the kit's
  `--paid` flag). `require_paid` stops before any request otherwise.
- Only https is used, except to this machine (localhost), so a local model
  server and the tests' fake server work.

Plain Python (urllib, json), no extra packages: it runs in Blender's Python
as well as your own.
"""
import importlib
import ipaddress
import json
import os
import time
import urllib.error
import urllib.parse
import urllib.request

NAMES = ("meshy", "tripo", "hunyuan", "pixellab")

# Most bytes a download may have (a textured GLB is usually 2-30 MB).
MAX_DOWNLOAD = 200 * 1024 * 1024
USER_AGENT = "open-subspace-ship-kit/1"

# Waits between status checks, in seconds; the tests set it to 0.
POLL_SECONDS = 5.0


class ProviderError(RuntimeError):
    """Something a person can act on: missing key, refused, timed out."""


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


def _local(host):
    if host in ("localhost",):
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


def check_url(url):
    """Only https, or plain http to this machine."""
    parts = urllib.parse.urlsplit(url)
    if parts.scheme == "https" or (parts.scheme == "http" and _local(parts.hostname or "")):
        return url
    raise ProviderError(f"refusing a {parts.scheme or 'non-http'} address from the service")


def _request(method, url, key=None, body=None, timeout=60):
    headers = {"User-Agent": USER_AGENT, "Accept": "application/json"}
    data = None
    if key:
        headers["Authorization"] = f"Bearer {key}"
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    return urllib.request.Request(check_url(url), data=data, headers=headers, method=method)


def http_json(method, url, key=None, body=None, timeout=60, service="the service"):
    """Sends a JSON request and returns the parsed JSON answer."""
    try:
        with urllib.request.urlopen(_request(method, url, key, body), timeout=timeout) as r:
            return json.loads(r.read(4 * 1024 * 1024).decode("utf-8") or "null")
    except urllib.error.HTTPError as e:
        raise ProviderError(_http_message(service, e.code, e)) from None
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        reason = getattr(e, "reason", e)
        raise ProviderError(f"could not reach {service}: {reason}") from None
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


def download(url, path, service="the service", magic=None):
    """Saves a URL to `path` (at most MAX_DOWNLOAD bytes). The link itself is
    never printed: services sign them."""
    try:
        with urllib.request.urlopen(_request("GET", url), timeout=300) as r:
            data = r.read(MAX_DOWNLOAD + 1)
    except urllib.error.HTTPError as e:
        raise ProviderError(f"downloading from {service} failed: HTTP {e.code}") from None
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        raise ProviderError(f"downloading from {service} failed: {getattr(e, 'reason', e)}") from None
    if len(data) > MAX_DOWNLOAD:
        raise ProviderError(f"the file from {service} is over {MAX_DOWNLOAD // 2**20} MB")
    if magic and not data.startswith(magic):
        raise ProviderError(f"{service} sent a file that is not the expected format")
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)
    return path


def poll(check, service, limit=600, log=print):
    """Calls check() until it returns something other than None, waiting
    POLL_SECONDS between calls, for at most `limit` seconds."""
    deadline = time.monotonic() + limit
    last = None
    while True:
        result, progress = check()
        if result is not None:
            return result
        if progress is not None and progress != last:
            log(f"{service}: {progress}%")
            last = progress
        if time.monotonic() > deadline:
            raise ProviderError(f"{service} took longer than {limit // 60} minutes; try again")
        time.sleep(POLL_SECONDS)


GLB_MAGIC = b"glTF"
