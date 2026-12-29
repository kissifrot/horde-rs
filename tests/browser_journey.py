"""Exercise the browser CLI against a local checkout with a cross-origin field."""
import json
import os
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import subprocess
import tempfile
import tomllib
from threading import Thread
import unittest


BINARY = Path("target/debug/horde").resolve()


class CheckoutTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.file = self.root / "scenario.json"

    def run_horde(self, *args, **env):
        return subprocess.run(
            [BINARY, "browser", self.file, *args],
            env={**os.environ, "TEST_CVC": "dummy", **env},
            text=True, capture_output=True, timeout=60,
        )

    def save(self, steps):
        self.file.write_text(json.dumps({"version": 1, "steps": steps}))

    def serve(self, folder):
        folder.mkdir()
        handler = partial(SimpleHTTPRequestHandler, directory=folder)
        server = self.enterContext(ThreadingHTTPServer(("127.0.0.1", 0), handler))
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        return f"http://127.0.0.1:{server.server_port}"

    def test_user_agent(self):
        agents = []

        class Inspect(SimpleHTTPRequestHandler):
            def do_GET(self):
                agent = self.headers["User-Agent"]
                if self.path == "/":
                    agents.append(agent)
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
                self.end_headers()
                self.wfile.write(("<script>if(navigator.userAgent===" + json.dumps(agent)
                                  + ")document.documentElement.id='matched'</script>").encode())

        server = self.enterContext(ThreadingHTTPServer(("127.0.0.1", 0), Inspect))
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        self.save([
            {"action": "goto", "url": f"http://127.0.0.1:{server.server_port}/"},
            {"action": "wait_visible", "selector": "html#matched"},
        ])
        default = "Horde/" + tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
        for options, expected in [([], default), (["-A", "Horde-Test"], "Horde-Test")]:
            result = self.run_horde(*options)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(agents[-1], expected)

    def test_locale(self):
        languages = []

        class Inspect(SimpleHTTPRequestHandler):
            def do_GET(self):
                if self.path == "/":
                    languages.append(self.headers.get("Accept-Language"))
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
                self.end_headers()
                self.wfile.write(b"<body><script>document.body.innerText=navigator.language</script>")

        server = self.enterContext(ThreadingHTTPServer(("127.0.0.1", 0), Inspect))
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        self.save([
            {"action": "goto", "url": f"http://127.0.0.1:{server.server_port}/"},
            {"action": "wait_visible", "selector": 'body:text-is("fr-FR")'},
        ])
        result = self.run_horde("--locale", "fr-FR")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(languages, ["fr-FR"])

    def test_optional_click(self):
        shop = self.root / "shop"
        url = self.serve(shop)
        (shop / "index.html").write_text("""
            <button id="keyboard" style="pointer-events:none" onclick="this.id='activated'">Continue</button>
            <button id="banner" hidden disabled onclick="this.id='dismissed'">Continue</button>
            <script>
              const banner = document.querySelector('#banner');
              setTimeout(() => banner.hidden=false, 150);
              setTimeout(() => banner.disabled=false, 3500);
            </script>
        """)
        self.save([
            {"action": "goto", "url": url + "/"},
            {"action": "click_if_visible", "selector": "#banner"},
            {"action": "click_if_visible", "selector": "#absent"},
            {"action": "click_if_visible", "selector": "#keyboard", "activation": "enter"},
            {"action": "wait_visible", "selector": "#activated"},
            {"action": "wait_visible", "selector": "#dismissed"},
        ])
        result = self.run_horde()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Completed 6 browser steps.", result.stdout)

    def test_late_overlay_during_click(self):
        shop = self.root / "shop"
        url = self.serve(shop)
        (shop / "index.html").write_text("""
            <button id="product" disabled onclick="document.body.id='opened'">Product</button>
            <div id="overlay" hidden style="position:fixed;inset:0;background:white">
              <button id="dismiss" onclick="this.parentNode.hidden=true">Continue</button>
            </div>
            <script>
              setTimeout(() => {
                document.querySelector('#overlay').hidden = false;
                document.querySelector('#product').disabled = false;
              }, 400);
            </script>
        """)
        self.save([
            {"action": "goto", "url": url + "/"},
            {"action": "click", "selector": "#product", "dismiss_with": "#dismiss"},
            {"action": "wait_visible", "selector": "#opened"},
        ])
        result = self.run_horde()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_missing_runtimes(self):
        self.save([{"action": "goto", "url": "http://127.0.0.1:1/"}])
        missing = str(self.root / "missing")
        invalid = self.run_horde("--validate", "--locale", "fr, en", PATH=missing)
        self.assertNotEqual(invalid.returncode, 0)
        self.assertIn("--locale", invalid.stderr)
        valid = self.run_horde("--validate", "--locale", "fr-FR", PATH=missing)
        self.assertEqual(valid.returncode, 0, valid.stderr)
        no_node = self.run_horde(PATH=missing)
        self.assertNotEqual(no_node.returncode, 0)
        self.assertIn("cannot start Node.js", no_node.stderr)
        no_browser = self.run_horde(HORDE_CHROMIUM_PATH=missing)
        self.assertNotEqual(no_browser.returncode, 0)
        self.assertIn(missing, no_browser.stderr)

    def test_checkout(self):
        shop = self.root / "shop"
        card = self.root / "card"
        shop_url = self.serve(shop)
        card_url = self.serve(card)
        (card / "field.html").write_text("""
            <input autocomplete="cc-csc" oninput="if(this.value==='dummy') parent.postMessage('ready','*')">
        """)
        (shop / "index.html").write_text(f"""
            <iframe src="{card_url}/field.html"></iframe>
            <button disabled class="pay" onclick="location.href='/confirmed.html'">Pay €42.00</button>
            <script>onmessage=e=>{{
                if(e.origin==='{card_url}' && e.data==='ready') document.querySelector('.pay').disabled=false;
            }}</script>
        """)
        (shop / "confirmed.html").write_text("<h1>Confirmation</h1>")
        self.save([
            {"action": "goto", "url": shop_url + "/"},
            {"action": "fill", "frame": f'iframe[src^="{card_url}/"]',
             "selector": "input[autocomplete=cc-csc]", "env": "TEST_CVC"},
            {"action": "click", "selector": "button.pay:visible"},
            {"action": "wait_url", "url": shop_url + "/confirmed.html"},
        ])
        result = self.run_horde()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Completed 4 browser steps.", result.stdout)


if __name__ == "__main__":
    unittest.main()
