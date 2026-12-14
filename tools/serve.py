import http.server, sys, os, json, time
ROOT, PORT, OUT = sys.argv[1], int(sys.argv[2]), sys.argv[3]
class H(http.server.SimpleHTTPRequestHandler):
    def __init__(s, *a, **k): super().__init__(*a, directory=ROOT, **k)
    def end_headers(s):
        s.send_header('Cache-Control', 'no-store'); super().end_headers()
    def do_GET(s):
        p = s.path.split('?')[0].lstrip('/') or 'index.html'
        f = os.path.join(ROOT, p)
        if 'br' in s.headers.get('Accept-Encoding', '') and os.path.exists(f + '.br'):
            data = open(f + '.br', 'rb').read()
            s.send_response(200)
            s.send_header('Content-Type', 'application/wasm' if p.endswith('.wasm') else 'text/javascript')
            s.send_header('Content-Encoding', 'br'); s.send_header('Content-Length', str(len(data)))
            s.end_headers(); s.wfile.write(data); return
        super().do_GET()
    def do_POST(s):
        b = s.rfile.read(int(s.headers.get('Content-Length', 0)))
        name = os.path.join(OUT, f'{int(time.time()*1000)}.json'); open(name, 'wb').write(b)
        print('REPORT', b.decode()[:600], flush=True)
        s.send_response(204); s.end_headers()
H.extensions_map['.wasm'] = 'application/wasm'; H.extensions_map['.crt'] = 'application/x-x509-ca-cert'
srv = http.server.ThreadingHTTPServer(('0.0.0.0', PORT), H)
if len(sys.argv) > 5:
    import ssl
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); ctx.load_cert_chain(sys.argv[4], sys.argv[5])
    srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
srv.serve_forever()
