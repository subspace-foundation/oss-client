"""Tripo text-to-model (https://developers.tripo3d.ai/, API v3).

POST /v3/generation/text-to-model, then GET /v3/tasks/{task_id} until
"success", then the GLB at data.output.model_url (a short-lived link).
"""
from urllib.parse import quote

from . import GLB_MAGIC, ProviderError, api_key, download, http_json, poll

NAME = "tripo"
KIND = "3d"
KEY_ENV = "TRIPO_API_KEY"
PAID = True
COST = "about $0.10-0.20 for a textured model (1 credit = $0.01; December 2026)"
BASE = "https://openapi.tripo3d.ai"

DEFAULTS = {
    "model": "v3.1-20260211",
    "texture": True,
    "pbr": True,
    "texture_quality": "standard",
    "face_limit": 30000,
}


def request_body(prompt, options=None, negative=None):
    body = {"prompt": prompt[:1024]}
    if negative:
        body["negative_prompt"] = negative[:255]
    body.update(DEFAULTS)
    body.update(options or {})
    return body


def _data(answer):
    if not isinstance(answer, dict) or answer.get("code") != 0:
        msg = str((answer or {}).get("message") or "") if isinstance(answer, dict) else ""
        raise ProviderError("tripo refused the request" + (f": {msg[:200]}" if msg else ""))
    return answer.get("data") or {}


def generate(prompt, out_glb, options=None, log=print, negative=None):
    key = api_key(NAME, KEY_ENV)
    data = _data(http_json("POST", f"{BASE}/v3/generation/text-to-model", key,
                           request_body(prompt, options, negative), service=NAME))
    task_id = str(data.get("task_id") or "")
    if not task_id:
        raise ProviderError("tripo did not return a task id")
    log(f"tripo: task {task_id} started")

    def check():
        d = _data(http_json("GET", f"{BASE}/v3/tasks/{quote(task_id, safe='')}", key, service=NAME))
        status = d.get("status")
        if status == "success":
            url = (d.get("output") or {}).get("model_url")
            if not url:
                raise ProviderError("tripo finished without a model")
            return url, 100
        if status in ("failed", "cancelled", "banned", "expired"):
            raise ProviderError(f"tripo task {status}")
        return None, d.get("progress")

    url = poll(check, NAME, limit=900, log=log)
    return download(url, out_glb, NAME, magic=GLB_MAGIC)
