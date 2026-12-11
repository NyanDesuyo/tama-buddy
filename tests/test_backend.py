"""End-to-end tests against the real backend and TUI; Python standard library only.
Run `cargo build` first, then `python3 -B -m unittest discover -s tests -v`.
"""
import concurrent.futures
import contextlib
import json
import os
from pathlib import Path
import signal
import socket
import sqlite3
import subprocess
import tempfile
import time
import unittest
import urllib.error
import urllib.request

BINARY = Path(__file__).resolve().parents[1] / 'target/debug/tama-buddy'


class BackendTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix='tama-backend-')
        self.addCleanup(self.directory.cleanup)
        self.db = Path(self.directory.name) / 'pet.sqlite3'
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            self.port = sock.getsockname()[1]
        self.url = f'http://127.0.0.1:{self.port}'
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        self.proc = None
        self.addCleanup(self.stop)
        self.start()

    def start(self):
        self.log = tempfile.TemporaryFile()
        self.addCleanup(self.log.close)
        self.proc = subprocess.Popen(
            [str(BINARY), '--server', '--db', str(self.db), '--bind', f'127.0.0.1:{self.port}'],
            stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log,
        )
        for _ in range(100):
            if self.proc.poll() is not None:
                self.log.seek(0)
                self.fail(self.log.read().decode(errors='replace'))
            try:
                if self.request('/health')[0] == 200:
                    return
            except (OSError, urllib.error.URLError):
                time.sleep(0.05)
        self.fail('Backend did not become ready')

    def stop(self):
        if self.proc is None:
            return
        proc = self.proc
        self.proc = None
        if proc.poll() is None:
            proc.send_signal(signal.SIGTERM)
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                self.fail('Backend failed to stop gracefully')
        self.assertEqual(proc.returncode, 0, 'Backend exited with non-zero status')

    def request_full(self, path, body=None, raw=None, method=None, headers=None, content_type=None):
        data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
        req_headers = {}
        if data is not None:
            req_headers['Content-Type'] = content_type if content_type is not None else 'application/json'
        elif content_type is not None:
            req_headers['Content-Type'] = content_type
        if headers:
            req_headers.update(headers)
        req = urllib.request.Request(self.url + path, data=data, headers=req_headers, method=method)
        try:
            response = self.opener.open(req, timeout=3)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            payload = response.read()
            resp_headers = response.headers
            ctype = resp_headers.get_content_type()
            if ctype == 'application/json' and payload:
                parsed = json.loads(payload.decode('utf-8'))
            else:
                parsed = payload
            return response.status, parsed, resp_headers

    def request(self, path, body=None, raw=None, method=None, headers=None, content_type=None):
        status, parsed, _ = self.request_full(
            path, body=body, raw=raw, method=method, headers=headers, content_type=content_type
        )
        return status, parsed

    def db_exec(self, sql, params=()):
        with contextlib.closing(sqlite3.connect(self.db)) as con:
            with con:
                con.execute(sql, params)

    def db_scalar(self, sql, params=()):
        with contextlib.closing(sqlite3.connect(self.db)) as con:
            return con.execute(sql, params).fetchone()[0]

    def test_embedded_web_assets_headers_and_etag(self):
        total = 0
        for path, content_type, expected in [
            ('/', 'text/html', b'<title>Tama Buddy'),
            ('/assets/app.css', 'text/css', b'prefers-reduced-motion'),
            ('/assets/app.js', 'text/javascript', b'api/pet/actions'),
            ('/favicon.svg', 'image/svg+xml', b'<svg'),
        ]:
            with self.opener.open(self.url + path, timeout=3) as response:
                self.assertEqual(response.status, 200)
                self.assertEqual(response.headers.get_content_type(), content_type)
                self.assertEqual(response.headers.get_content_charset(), 'utf-8')
                self.assertEqual(response.headers['Cache-Control'], 'no-cache')
                self.assertEqual(response.headers['X-Frame-Options'], 'DENY')
                self.assertEqual(response.headers['X-Content-Type-Options'], 'nosniff')
                self.assertEqual(response.headers['Referrer-Policy'], 'no-referrer')
                self.assertIn("frame-ancestors 'none'", response.headers['Content-Security-Policy'])
                etag = response.headers['ETag']
                self.assertTrue(etag)
                content = response.read()
                self.assertIn(expected, content)
                total += len(content)

            # Conditional GET with matching ETag returns 304 Not Modified.
            status, body, headers = self.request_full(path, headers={'If-None-Match': etag})
            self.assertEqual(status, 304)
            self.assertEqual(body, b'')
            self.assertEqual(headers['Cache-Control'], 'no-cache')
            self.assertEqual(headers['ETag'], etag)

        self.assertLess(total, 98_304, 'The buildless UI should stay lightweight')

        # API and health responses must not be cached.
        status, data, headers = self.request_full('/health')
        self.assertEqual(status, 200)
        self.assertEqual(data, 'ok')
        self.assertEqual(headers['Cache-Control'], 'no-store')
        self.assertEqual(headers['X-Content-Type-Options'], 'nosniff')

        status, _, headers = self.request_full('/api/pet')
        self.assertEqual(status, 200)
        self.assertEqual(headers['Cache-Control'], 'no-store')

    def test_api_validation_csrf_concurrency_and_restart(self):
        status, initial = self.request('/api/pet')
        self.assertEqual(status, 200)
        self.assertIsNone(initial['pet'])
        self.assertNotIn('action_applied', initial)

        # CLI --status with no pet and --health against live server.
        status_out = subprocess.run(
            [str(BINARY), '--status', '--url', self.url],
            capture_output=True, text=True, check=True,
        )
        self.assertIn('No buddy yet', status_out.stdout)

        health_out = subprocess.run(
            [str(BINARY), '--health', '--url', self.url],
            capture_output=True, text=True, check=True,
        )
        self.assertEqual(health_out.stdout.strip(), 'ok')

        # Validation, HTTP error contracts, and CSRF protection.
        self.assertEqual(self.request('/api/pet/actions', {'action': 'feed'})[0], 404)
        self.assertEqual(self.request('/api/pet', {'name': 'a' * 21})[0], 400)
        self.assertEqual(self.request('/api/pet', {'name': 'bad\nname'})[0], 400)
        self.assertEqual(self.request('/api/pet', {'name': 'bad\x1bname'})[0], 400)
        self.assertEqual(self.request('/api/pet', raw=b'{')[0], 400)
        self.assertEqual(self.request('/api/pet', {'name': 'Mochi', 'extra': 1})[0], 422)
        self.assertEqual(self.request('/api/pet/actions', {'action': 'unknown'})[0], 422)
        self.assertEqual(self.request('/api/pet/actions', {'action': 'feed', 'extra': 1})[0], 422)
        self.assertEqual(self.request('/api/pet', raw=b'{"name":"Mochi"}', content_type='text/plain')[0], 415)
        self.assertEqual(self.request('/api/pet', raw=b'{"name":"' + b'a' * 5000 + b'"}')[0], 413)
        self.assertEqual(self.request('/missing')[0], 404)

        mna_status, mna_body = self.request('/api/pet', method='DELETE')
        self.assertEqual(mna_status, 405)
        self.assertIn('error', mna_body)
        self.assertEqual(self.request('/api/pet/actions', method='GET')[0], 405)

        # Cross-origin POSTs must be rejected with 403 JSON.
        self.assertEqual(
            self.request('/api/pet', {'name': 'Evil'}, headers={'Sec-Fetch-Site': 'cross-site'})[0],
            403,
        )
        self.assertEqual(
            self.request('/api/pet', {'name': 'Evil'}, headers={'Origin': 'http://evil.example:3000'})[0],
            403,
        )
        self.assertEqual(
            self.request('/api/pet', {'name': 'Evil'}, headers={'Origin': 'null'})[0],
            403,
        )

        # Concurrent hatch requests cannot replace a living buddy; same-origin headers allowed.
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            responses = list(
                pool.map(
                    lambda _: self.request(
                        '/api/pet',
                        {'name': "Nori ' もち"},
                        headers={'Origin': self.url, 'Sec-Fetch-Site': 'same-origin'},
                    ),
                    range(4),
                )
            )
        self.assertEqual(sorted(status for status, _ in responses), [201, 409, 409, 409])

        # Applied feed sets action_applied=True and boosts fullness to 100.
        status, data = self.request('/api/pet/actions', {'action': 'feed'})
        self.assertEqual(status, 200)
        self.assertTrue(data['action_applied'])
        self.assertEqual(data['pet']['fullness'], 100)
        events_after_feed = list(data['events'])

        # Cooldown rejection returns HTTP 200 with action_applied=False and does not pollute events.
        cd_status, cd_data = self.request('/api/pet/actions', {'action': 'play'})
        self.assertEqual(cd_status, 200)
        self.assertFalse(cd_data['action_applied'])
        self.assertIn('cooldown', cd_data['message'])
        self.assertEqual(cd_data['pet']['care_points'], data['pet']['care_points'])
        self.assertEqual(cd_data['events'], events_after_feed)

        # Clean & medicine actions work once cooldown passes (simulated via DB last_action).
        self.db_exec('UPDATE pet SET hygiene=50, health=60, last_action=last_action-10')
        c_status, c_data = self.request('/api/pet/actions', {'action': 'clean'})
        self.assertEqual(c_status, 200)
        self.assertTrue(c_data['action_applied'])
        self.assertEqual(c_data['pet']['hygiene'], 100)

        self.db_exec('UPDATE pet SET last_action=last_action-10')
        m_status, m_data = self.request('/api/pet/actions', {'action': 'medicine'})
        self.assertEqual(m_status, 200)
        self.assertTrue(m_data['action_applied'])
        self.assertEqual(m_data['pet']['health'], 85)

        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            responses = list(pool.map(lambda _: self.request('/api/pet/actions', {'action': 'sleep'}), range(12)))
        self.assertTrue(all(status == 200 for status, _ in responses))
        expected = self.request('/api/pet')[1]['pet']
        self.assertFalse(expected['sleeping'])

        self.stop()
        self.start()
        self.assertEqual(self.request('/api/pet')[1]['pet'], expected)
        result = subprocess.run(
            [str(BINARY), '--status', '--url', self.url],
            capture_output=True, text=True, check=True,
        )
        self.assertIn("Nori ' もち", result.stdout)

    def test_simulation_runs_without_tui_and_death_replacement(self):
        # Blank/whitespace name defaults to Mochi.
        status, hatched = self.request('/api/pet', {'name': '   '})
        self.assertEqual(status, 201)
        self.assertEqual(hatched['pet']['name'], 'Mochi')

        # Move the saved clock back ten minutes; do not issue a request to tick it.
        self.db_exec('UPDATE pet SET last_tick=last_tick-600')
        deadline = time.monotonic() + 4
        fullness = None
        while time.monotonic() < deadline:
            fullness = self.db_scalar('SELECT fullness FROM pet')
            if fullness == 78:
                break
            time.sleep(0.05)
        self.assertEqual(fullness, 78, 'Backend must tick even with no connected client')
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            results = list(pool.map(lambda _: self.request('/api/pet'), range(12)))
        self.assertTrue(all(data['pet']['fullness'] == 78 for _, data in results))

        # Verify death sets died_at, dead care returns action_applied=False, then replacement works.
        self.db_exec('UPDATE pet SET health=1,fullness=0,last_tick=last_tick-600')
        dead_snap = self.request('/api/pet')[1]
        self.assertEqual(dead_snap['pet']['health'], 0)
        self.assertIsNotNone(dead_snap['pet']['died_at'])

        dead_care_status, dead_care = self.request('/api/pet/actions', {'action': 'medicine'})
        self.assertEqual(dead_care_status, 200)
        self.assertFalse(dead_care['action_applied'])
        self.assertEqual(dead_care['pet']['health'], 0)

        self.assertEqual(self.request('/api/pet', {'name': 'New buddy'})[0], 201)
        self.assertEqual(self.request('/api/pet')[1]['pet']['health'], 100)

    def test_bond_points_and_growth_are_exposed_and_saved(self):
        status, data = self.request('/api/pet', {'name': 'Mochi'})
        self.assertEqual(status, 201)
        self.assertEqual(data['progression']['bond_level'], 1)
        self.assertEqual(data['progression']['next_stage'], 'Child')
        self.assertEqual(data['progression']['care_points'], 0)
        # Age across the 1-hour boundary while last_tick is still in the Baby stage.
        self.db_exec('UPDATE pet SET born=born-3600,last_tick=last_tick-600,care_points=36')
        status, data = self.request('/api/pet/actions', {'action': 'feed'})
        self.assertEqual(status, 200)
        self.assertTrue(data['action_applied'])
        self.assertEqual(data['pet']['care_points'], 40)
        self.assertEqual(data['progression']['bond_level'], 2)
        self.assertEqual(data['progression']['stage'], 'Child')
        self.assertEqual(data['progression']['bond_progress'], 0)
        self.assertTrue(data['progression']['achievements'][1]['unlocked'])
        self.assertIn('bond level 2', data['message'])
        self.assertTrue(any('grew into a Child' in e for e in data['events']))

        self.request('/api/pet/actions', {'action': 'sleep'})
        self.assertEqual(self.request('/api/pet')[1]['pet']['care_points'], 40)
        self.stop()
        self.start()
        self.assertEqual(self.request('/api/pet')[1]['progression']['care_points'], 40)

    def test_cli_validation_and_health_failure(self):
        help_res = subprocess.run([str(BINARY), '--help'], capture_output=True, text=True)
        self.assertEqual(help_res.returncode, 0)
        self.assertIn('--health', help_res.stdout)
        self.assertIn('127.0.0.1:3000', help_res.stdout)

        for bad_args in [
            ['--server', '--db', ''],
            ['--server', '--health'],
            ['--tui', '--bind', '127.0.0.1:3000'],
            ['--unknown-flag'],
        ]:
            res = subprocess.run([str(BINARY), *bad_args], capture_output=True, text=True)
            self.assertNotEqual(res.returncode, 0, f'Expected failure for {bad_args}')

        # --health against an unused port exits non-zero.
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            closed_port = sock.getsockname()[1]
        res = subprocess.run(
            [str(BINARY), '--health', '--url', f'http://127.0.0.1:{closed_port}'],
            capture_output=True, text=True,
        )
        self.assertNotEqual(res.returncode, 0)

    @unittest.skipUnless(os.name == 'posix', 'PTY test needs a Unix terminal')
    def test_tui_uses_api_and_quitting_keeps_backend_alive(self):
        import fcntl
        import pty
        import select
        import struct
        import termios

        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 32, 90, 0, 0))

        def attach_ctty():
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        process = subprocess.Popen(
            [str(BINARY), '--tui', '--url', self.url],
            stdin=slave,
            stdout=slave,
            stderr=slave,
            start_new_session=True,
            preexec_fn=attach_ctty,
            env={**os.environ, 'TERM': 'xterm-256color'},
        )
        os.close(slave)
        output = bytearray()

        def wait_for(needle, timeout=5.0):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                if needle in output:
                    return
                if select.select([master], [], [], 0.05)[0]:
                    try:
                        chunk = os.read(master, 65536)
                        if not chunk:
                            break
                        output.extend(chunk)
                    except OSError:
                        break
            self.fail(
                f'Timed out waiting for {needle!r} in TUI output:\n'
                f'{output.decode(errors="replace")}'
            )

        try:
            wait_for(b'THE NURSERY')
            os.write(master, b'Nori\r')
            wait_for(b'WELLBEING')
            os.write(master, b'f')
            wait_for(b'100/100')
            os.write(master, b'q')
            process.wait(timeout=5)
            self.assertEqual(process.returncode, 0, output.decode(errors='replace'))
            self.assertIn(b'WELLBEING', output)
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
            os.close(master)

        self.assertIsNone(self.proc.poll())
        data = self.request('/api/pet')[1]
        self.assertEqual(data['pet']['name'], 'Nori')
        self.assertEqual(data['pet']['fullness'], 100)


if __name__ == '__main__':
    unittest.main()
