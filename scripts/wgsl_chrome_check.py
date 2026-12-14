"""Compile WGSL modules with headless Chrome's WebGPU and fail on any error.

naga accepts shaders that Chrome's Tint rejects: an implicit-derivative op
(`textureSample`, `dpdx`) after an early `return` in non-uniform control flow
passes naga 30 and makes Chrome refuse the whole pipeline. This is the gate for
what the browser build compiles.

Usage: wgsl_chrome_check.py DIR, where every DIR/*.wgsl is one complete module.
Needs Playwright with its chrome-headless-shell and a GPU Chrome reaches through
Vulkan. `render::shaders::every_module_compiles_in_chrome` drives it.
"""

import asyncio
import pathlib
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from playwright.async_api import async_playwright

# chrome-headless-shell, not the new headless: only this gets a real adapter.
CHROME_ARGS = ["--enable-unsafe-webgpu", "--use-angle=vulkan", "--enable-features=Vulkan"]

COMPILE = """
async (modules) => {
  if (!navigator.gpu) return { fatal: "navigator.gpu is missing" };
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) return { fatal: "no WebGPU adapter" };
  const device = await adapter.requestDevice();
  const errors = [];
  for (const [name, code] of modules) {
    device.pushErrorScope("validation");
    const module = device.createShaderModule({ label: name, code });
    const info = await module.getCompilationInfo();
    const scoped = await device.popErrorScope();
    const lines = code.split("\\n");
    const found = info.messages
      .filter((m) => m.type === "error")
      .map((m) => `${name}:${m.lineNum}:${m.linePos}: ${m.message}\\n    ${(lines[m.lineNum - 1] ?? "").trim()}`);
    if (scoped && found.length === 0) found.push(`${name}: ${scoped.message}`);
    errors.push(...found);
  }
  return { checked: modules.length, errors };
}
"""


class Blank(BaseHTTPRequestHandler):
    """WebGPU needs a secure context, so the page is served from localhost."""

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(b"<!doctype html><title>wgsl</title>")

    def log_message(self, *_):
        pass


async def check(modules):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Blank)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        async with async_playwright() as p:
            browser = await p.chromium.launch(headless=True, args=CHROME_ARGS)
            page = await browser.new_page()
            await page.goto(f"http://localhost:{server.server_port}/")
            result = await page.evaluate(COMPILE, modules)
            await browser.close()
    finally:
        server.shutdown()
    return result


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: wgsl_chrome_check.py DIR")
    files = sorted(pathlib.Path(sys.argv[1]).glob("*.wgsl"))
    if not files:
        sys.exit(f"no .wgsl files in {sys.argv[1]}")
    modules = [[f.stem, f.read_text()] for f in files]
    result = asyncio.run(check(modules))
    if "fatal" in result:
        sys.exit(f"cannot compile in Chrome: {result['fatal']}")
    for e in result["errors"]:
        print(e)
    print(f"{result['checked']} modules compiled, {len(result['errors'])} errors")
    sys.exit(1 if result["errors"] else 0)


if __name__ == "__main__":
    main()
