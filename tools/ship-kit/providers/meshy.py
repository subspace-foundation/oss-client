"""Meshy text-to-3D (https://docs.meshy.ai/en/api/text-to-3d).

One task makes a textured model: POST /openapi/v2/text-to-3d, then
GET /openapi/v2/tasks/{id} until SUCCEEDED, then the GLB at
output.model_urls.glb.
"""
from urllib.parse import quote

from . import GLB_MAGIC, ProviderError, api_key, download, http_json, poll

NAME = "meshy"
KIND = "3d"
KEY_ENV = "MESHY_API_KEY"
PAID = True
COST = "about 30 credits for a textured model, 20 without texture (December 2026)"
BASE = "https://api.meshy.ai"

DEFAULTS = {
    "ai_model": "latest",
    "should_texture": True,
    "texture_model": "meshy-7",
    "target_polycount": 30000,
    "should_remesh": True,
    "target_formats": ["glb"],
    "origin_at": "center",
}


def request_body(prompt, options=None):
    """The JSON sent to create the task. `options` may override DEFAULTS with
    any documented field (for example texture_prompt, enable_pbr)."""
    body = {"prompt": prompt[:800]}
    body.update(DEFAULTS)
    body.update(options or {})
    if not body.get("should_texture"):
        body.pop("texture_model", None)
    return body


def generate(prompt, out_glb, options=None, log=print):
    key = api_key(NAME, KEY_ENV)
    task = http_json("POST", f"{BASE}/openapi/v2/text-to-3d", key, request_body(prompt, options),
                     service=NAME)
    task_id = str((task or {}).get("id") or (task or {}).get("result") or "")
    if not task_id:
        raise ProviderError("meshy did not return a task id")
    log(f"meshy: task {task_id} started")

    def check():
        t = http_json("GET", f"{BASE}/openapi/v2/tasks/{quote(task_id, safe='')}", key, service=NAME) or {}
        status = t.get("status")
        if status == "SUCCEEDED":
            urls = (t.get("output") or {}).get("model_urls") or t.get("model_urls") or {}
            if not urls.get("glb"):
                raise ProviderError("meshy finished without a GLB")
            return urls["glb"], 100
        if status in ("FAILED", "CANCELED"):
            msg = ((t.get("task_error") or {}).get("message") or "").strip()[:200]
            raise ProviderError(f"meshy task {status.lower()}" + (f": {msg}" if msg else ""))
        return None, t.get("progress")

    url = poll(check, NAME, limit=900, log=log)
    return download(url, out_glb, NAME, magic=GLB_MAGIC)
