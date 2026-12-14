#!/usr/bin/env python3
"""we dev server: static files + agent endpoints. Stdlib only.

usage: devserver.py <root> <port> <outdir> [cert.pem key.pem]

  GET  /...                          static files from <root> (serves <file>.br when the client accepts br)
  POST /report                       JSON body -> <outdir>/<ms>.json, echoed to stdout
  POST /snapshot?pose=<n>&run=<id>   PNG body  -> <outdir>/snapshots/<run>/<pose>__<device>__<ms>.png
                                     + .json sidecar (ua, device, pose, run, remote, bytes, sha256, meta)
                                     optional &meta=<url-encoded JSON from the page>

Responds 201 with the saved file name for /snapshot. Protocol is kept minimal on purpose:
a Rust dev server will replace this file later with the same endpoints.
"""
import hashlib, http.server, json, os, re, sys, time
from urllib.parse import urlsplit, parse_qs

ROOT, PORT, OUT = sys.argv[1], int(sys.argv[2]), sys.argv[3]
os.makedirs(OUT, exist_ok=True)
MAX_SNAPSHOT = 64 * 1024 * 1024


def slug(s, n=40):
    return (re.sub(r'[^A-Za-z0-9._-]+', '-', s).strip('-') or 'x')[:n]


def device_of(ua):
    """Short device tag from the User-Agent (best effort)."""
    m = re.search(r'iPhone|iPad|Android|Macintosh|Windows|Linux', ua or '')
    os_ = m.group(0) if m else 'unknown'
    for pat, name in ((r'Edg/(\d+)', 'edge'), (r'Chrome/(\d+)', 'chrome'), (r'Firefox/(\d+)', 'firefox'), (r'Version/(\d+)[.\d]* .*Safari', 'safari')):
        b = re.search(pat, ua or '')
        if b:
            return f'{os_}-{name}{b.group(1)}'.lower()
    return os_.lower()


class H(http.server.SimpleHTTPRequestHandler):
    def __init__(s, *a, **k):
        super().__init__(*a, directory=ROOT, **k)

    def end_headers(s):
        s.send_header('Cache-Control', 'no-store')
        super().end_headers()

    def do_GET(s):
        p = s.path.split('?')[0].lstrip('/') or 'index.html'
        f = os.path.join(ROOT, p)
        if 'br' in s.headers.get('Accept-Encoding', '') and os.path.exists(f + '.br'):
            data = open(f + '.br', 'rb').read()
            s.send_response(200)
            s.send_header('Content-Type', 'application/wasm' if p.endswith('.wasm') else 'text/javascript')
            s.send_header('Content-Encoding', 'br')
            s.send_header('Content-Length', str(len(data)))
            s.end_headers()
            s.wfile.write(data)
            return
        super().do_GET()

    def do_POST(s):
        u = urlsplit(s.path)
        n = int(s.headers.get('Content-Length', 0))
        if u.path == '/snapshot':
            return s.snapshot(u, n)
        b = s.rfile.read(n)
        name = os.path.join(OUT, f'{int(time.time() * 1000)}.json')
        open(name, 'wb').write(b)
        print('REPORT', b.decode(errors='replace')[:600], flush=True)
        s.send_response(204)
        s.end_headers()

    def snapshot(s, u, n):
        if n <= 0 or n > MAX_SNAPSHOT:
            s.send_response(413 if n > 0 else 400); s.end_headers(); return
        body = s.rfile.read(n)
        if not body.startswith(b'\x89PNG\r\n\x1a\n'):
            s.send_response(415); s.end_headers(); s.wfile.write(b'body must be PNG'); return
        q = {k: v[0] for k, v in parse_qs(u.query).items()}
        ua = s.headers.get('User-Agent', '')
        pose, run, dev = slug(q.get('pose', 'pose')), slug(q.get('run', 'run')), device_of(ua)
        ts = int(time.time() * 1000)
        d = os.path.join(OUT, 'snapshots', run)
        os.makedirs(d, exist_ok=True)
        base = os.path.join(d, f'{pose}__{dev}__{ts}')
        open(base + '.png', 'wb').write(body)
        try:
            meta = json.loads(q['meta']) if 'meta' in q else None
        except ValueError:
            meta = q.get('meta')
        side = {'pose': q.get('pose'), 'run': q.get('run'), 'device': dev, 'ua': ua, 'remote': s.client_address[0],
                'ts_ms': ts, 'bytes': len(body), 'sha256': hashlib.sha256(body).hexdigest(), 'meta': meta,
                'query': {k: v for k, v in q.items() if k != 'meta'}}
        json.dump(side, open(base + '.json', 'w'), indent=1)
        print('SNAPSHOT', base + '.png', len(body), 'bytes', dev, flush=True)
        s.send_response(201)
        s.send_header('Content-Type', 'application/json')
        s.end_headers()
        s.wfile.write(json.dumps({'saved': base + '.png'}).encode())


H.extensions_map['.wasm'] = 'application/wasm'
H.extensions_map['.crt'] = 'application/x-x509-ca-cert'
srv = http.server.ThreadingHTTPServer(('0.0.0.0', PORT), H)
if len(sys.argv) > 5:
    import ssl
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(sys.argv[4], sys.argv[5])
    srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
print(f'serving {ROOT} on :{PORT} ({"https" if len(sys.argv) > 5 else "http"}), out -> {OUT}', flush=True)
srv.serve_forever()
