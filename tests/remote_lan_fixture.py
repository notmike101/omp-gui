"""Provision a disposable OMP host and a LAN TLS proxy for manual Android acceptance."""

import argparse
from contextlib import ExitStack, closing
import datetime as dt
import http.client
import http.server
import ipaddress
import json
import os
import socket
import ssl
import subprocess
import threading
from urllib.error import HTTPError
from urllib.request import HTTPSHandler, ProxyHandler, build_opener
from pathlib import Path
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import NameOID, ExtendedKeyUsageOID

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("bin_dir", type=Path, help="directory containing omp-host.exe and, if launching the desktop, omp-gui.exe")
parser.add_argument("omp", type=Path, help="pinned OMP executable")
parser.add_argument("lan_ipv4", type=ipaddress.IPv4Address, help="assigned physical LAN address")
parser.add_argument("scratch", type=Path, help="new directory for this test")
parser.add_argument("--verify-tls", action="store_true", help="verify LAN HTTPS from Windows and exit")
parser.add_argument("--exercise", action="store_true", help="run the remote acceptance over verified LAN HTTPS")
parser.add_argument("--no-desktop", action="store_true", help="run the fixture without starting the desktop window")
parser.add_argument("--tls-from", type=Path, help="reuse certificates from an earlier disposable LAN fixture")
parser.add_argument("--port", type=int, default=0, help="reuse a fixture port, or let Windows choose one")
parser.add_argument("--wsl-bun", nargs=2, metavar=("DISTRO", "BUN_EXE"),
                    help="prepare a disposable x64 glibc WSL distro for the Android Bun update test")
args = parser.parse_args()
if not 0 <= args.port <= 65535:
    parser.error("port must be between 0 and 65535")
private_lans = ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")
if not any(args.lan_ipv4 in ipaddress.IPv4Network(block) for block in private_lans):
    parser.error("choose the workstation's private LAN IPv4 address")
if args.wsl_bun and (args.verify_tls or args.exercise):
    parser.error("--wsl-bun starts an interactive Android fixture")
ip = str(args.lan_ipv4)
engine = args.omp.resolve(strict=True)
host_exe = (args.bin_dir / "omp-host.exe").resolve(strict=True)
desktop_exe = None if args.no_desktop else (args.bin_dir / "omp-gui.exe").resolve(strict=True)

from host_e2e import Host, SyntheticModel
from remote_e2e import exercise


class LanFixtureModel(SyntheticModel):
    def do_GET(self):
        if self.path == "/fixture-mcp":
            self.send_error(401, "Synthetic credential required")
        else:
            super().do_GET()

    def do_POST(self):
        if self.path == "/fixture-mcp":
            self.rfile.read(int(self.headers["Content-Length"]))
            self.send_error(401, "Synthetic credential required")
        else:
            super().do_POST()


root = args.scratch.resolve()
root.mkdir()

home, agent, workspace = root/'home', root/'home'/'agent', root/'workspace'
agent.mkdir(parents=True, exist_ok=True)
workspace.mkdir(exist_ok=True)
extension = Path(__file__).resolve().parent / "fixtures/omp/fixture-tui.ts"
(agent / "extensions").mkdir()
(agent / "extensions" / extension.name).write_bytes(extension.read_bytes())
login_extension = extension.with_name("android-login.ts")
(agent / "extensions" / login_extension.name).write_bytes(login_extension.read_bytes())

def certificate(label, ca=None, ca_key=None):
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, label)])
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    now = dt.datetime.now(dt.timezone.utc)
    is_ca = ca is None
    builder = (x509.CertificateBuilder().subject_name(name).issuer_name(ca.subject if ca else name)
        .public_key(key.public_key()).serial_number(x509.random_serial_number())
        .not_valid_before(now-dt.timedelta(hours=1)).not_valid_after(now+dt.timedelta(days=2))
        .add_extension(x509.BasicConstraints(ca=is_ca, path_length=0 if is_ca else None), critical=True)
        .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False)
        .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key((ca_key or key).public_key()), critical=False)
        .add_extension(x509.KeyUsage(digital_signature=not is_ca, content_commitment=False,
            key_encipherment=not is_ca, data_encipherment=False, key_agreement=False,
            key_cert_sign=is_ca, crl_sign=is_ca, encipher_only=False, decipher_only=False), critical=True))
    if ca:
        builder = builder.add_extension(x509.SubjectAlternativeName([x509.IPAddress(ipaddress.IPv4Address(ip))]), critical=False)
        builder = builder.add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
    return builder.sign(ca_key or key, hashes.SHA256()), key

certificates = args.tls_from.resolve(strict=True) if args.tls_from else root
if args.tls_from:
    leaf = x509.load_pem_x509_certificate((certificates / 'leaf.pem').read_bytes())
    addresses = leaf.extensions.get_extension_for_class(x509.SubjectAlternativeName).value
    if args.lan_ipv4 not in addresses.get_values_for_type(x509.IPAddress):
        parser.error("the earlier fixture certificate does not cover the selected LAN address")
else:
    ca, ca_key = certificate('OMP disposable LAN acceptance CA')
    leaf, leaf_key = certificate(ip, ca, ca_key)
    (certificates/'OMP-LAN-acceptance-CA.crt').write_bytes(ca.public_bytes(serialization.Encoding.DER))
    (certificates/'ca.pem').write_bytes(ca.public_bytes(serialization.Encoding.PEM))
    (certificates/'leaf.pem').write_bytes(leaf.public_bytes(serialization.Encoding.PEM))
    (certificates/'leaf.key').write_bytes(leaf_key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
class BufferedFixtureConnection(http.client.HTTPConnection):
    # The host can reject a revoked request as soon as it receives headers.
    # Buffer the bounded fixture request so Python does not send its body on a closing socket.
    request_parts = None

    def request(self, method, url, body=None, headers=None, *, encode_chunked=False):
        self.request_parts = []
        try:
            super().request(method, url, body, headers or {}, encode_chunked=encode_chunked)
            request_bytes = b"".join(self.request_parts)
        finally:
            self.request_parts = None
        super().send(request_bytes)

    def send(self, data):
        if self.request_parts is None:
            super().send(data)
        else:
            self.request_parts.append(data)


class Proxy(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *args): pass
    def handle(self):
        try:
            super().handle()
        except (BrokenPipeError, ConnectionResetError):
            # The reconnect scenario deliberately closes a client before it reads the reply.
            pass
    def do_GET(self): self.forward()
    def do_POST(self): self.forward()
    def do_PATCH(self): self.forward()
    def do_DELETE(self): self.forward()
    def forward(self):
        if self.headers.get('Host') != authority:
            self.send_error(421)
            return
        length = int(self.headers.get('Content-Length', '0'))
        if length < 0 or length > 2*1024*1024:
            self.send_error(413)
            return
        headers = {key:self.headers[key] for key in ('Cookie','Origin','Content-Type','Accept') if key in self.headers}
        headers.update({'Host':authority,'X-Forwarded-Proto':'https'})
        stale = root / "stale-event-epoch"
        if "/events?" in self.path and stale.exists():
            stale.unlink()
            self.path = self.path.split("?")[0] + "?after=0&epoch=00000000-0000-0000-0000-000000000000"
        with closing(BufferedFixtureConnection('127.0.0.1', remote_port, timeout=12)) as conn:
            try:
                conn.request(self.command,self.path,body=self.rfile.read(length) if length else None,headers=headers)
                res = conn.getresponse()
                body = res.read()
            except OSError as error:
                print(f"Fixture proxy upstream error: {type(error).__name__} ({error.errno})", flush=True)
                self.send_error(502)
                return
        lost_ack = root / "drop-action-ack"
        if self.path.endswith("/actions") and res.status == 200 and lost_ack.exists():
            lost_ack.unlink()
            self.close_connection = True
            return
        self.send_response(res.status)
        for key, value in res.getheaders():
            if key.lower() not in {'connection','transfer-encoding','content-length','server','date'}:
                self.send_header(key,value)
        self.send_header('Content-Length',str(len(body)))
        self.end_headers()
        self.wfile.write(body)

with ExitStack() as fixtures, http.server.ThreadingHTTPServer((ip, args.port),Proxy) as proxy, http.server.ThreadingHTTPServer(('127.0.0.1',0),LanFixtureModel) as model:
    authority = f'{ip}:{proxy.server_port}'
    origin = 'https://'+authority
    with socket.socket() as free:
        free.bind(('127.0.0.1',0))
        remote_port = free.getsockname()[1]
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(certificates/'leaf.pem', certificates/'leaf.key')
    proxy.socket = context.wrap_socket(proxy.socket,server_side=True)
    (agent/'models.yml').write_text(f"""providers:
  fixture:
    baseUrl: http://127.0.0.1:{model.server_port}/v1
    api: openai-completions
    apiKey: fixture-only
    models:
      - id: fixture-model
        name: Fixture Model
        contextWindow: 32768
        maxTokens: 1024
""",encoding='utf-8')
    baseline = {'SYSTEMROOT','WINDIR','COMSPEC','PATH','PATHEXT','SYSTEMDRIVE'}
    env = {key:value for key,value in os.environ.items() if key.upper() in baseline}
    env.update({name:str(home) for name in ('HOME','USERPROFILE','APPDATA','LOCALAPPDATA','TEMP','TMP')})
    env.update(OMP_GUI_OMP=str(engine),PI_CODING_AGENT_DIR=str(agent),OMP_GUI_DATA_DIR=str(root/'gui'),OMP_REMOTE_ORIGIN=origin,OMP_REMOTE_PORT=str(remote_port))
    account_fixture = agent / 'synthetic-account.json'
    account_fixture.write_text(json.dumps({'version': 1, 'credentials': [{
        'provider': 'fixture-android-account', 'credential': {'type': 'api_key', 'key': 'synthetic-android-stored-key'},
    }]}), encoding='utf-8')
    subprocess.run([engine, 'auth', 'import', account_fixture], cwd=workspace, env=env,
                   check=True, capture_output=True, timeout=15)
    account_fixture.unlink()
    wsl_bun = None
    if args.wsl_bun:
        from wsl_bun_e2e import bun_fixture
        distro, binary = args.wsl_bun
        guest_home, guest_env, *_ = fixtures.enter_context(bun_fixture(Path(binary).resolve(strict=True), distro))
        keys = ("BUN_INSTALL_GLOBAL_DIR", "BUN_INSTALL_BIN", "BUN_INSTALL_CACHE_DIR", "XDG_CONFIG_HOME", "NPM_CONFIG_USERCONFIG")
        env.update({key: guest_env[key] for key in keys}, WSLENV=":".join(f"{key}/u" for key in keys))
        wsl_bun = {"distro": distro, "home": guest_home}
    threading.Thread(target=model.serve_forever,daemon=True).start()
    host = Host(host_exe, env, workspace)
    threading.Thread(target=proxy.serve_forever, daemon=True).start()
    desktop = None
    try:
        host.request('/v1/workspaces',{'project':'Synthetic LAN','name':'Android acceptance','paths':[str(workspace)]})
        if wsl_bun:
            registered = host.request('/v1/workspaces', {'project': 'Synthetic LAN', 'name': 'Android WSL Bun update',
                'roots': [{'path': wsl_bun['home'] + '/workspace', 'environment': 'wsl:' + wsl_bun['distro']}]})
            wsl_bun.update(workspace_id=registered['id'], root_id=registered['roots'][0]['id'])
        if desktop_exe:
            desktop = subprocess.Popen([desktop_exe], cwd=workspace, env=env)
        (root/'ready.json').write_text(json.dumps({
            'origin': origin, 'pid': desktop.pid if desktop else None, 'host': host.process.pid,
            'remote_port': remote_port, 'model_port': model.server_port,
            'tls_issuer': leaf.issuer.get_attributes_for_oid(NameOID.COMMON_NAME)[0].value,
            'wsl_bun': wsl_bun,
            'account_fixture': True,
        }))
        print(f'LAN proxy ready at {origin}', flush=True)
        print("Android user CA:", certificates / "OMP-LAN-acceptance-CA.crt", flush=True)
        if args.verify_tls or args.exercise:
            tls = ssl.create_default_context(cafile=str(certificates / 'ca.pem'))
            client = build_opener(ProxyHandler({}), HTTPSHandler(context=tls))
            with client.open(origin + '/', timeout=8) as response:
                assert response.status == 200 and response.headers['Cache-Control'] == 'no-store'
                assert b'OMP GUI' in response.read()
            try:
                client.open(origin + '/v1/hello', timeout=8)
                raise AssertionError('An unpaired HTTPS client reached the workbench API')
            except HTTPError as error:
                assert error.code == 401
            print('PASS: LAN TLS chain, IP subject alternative name, assets and unpaired denial', flush=True)
            if args.exercise:
                def connect_tls():
                    return http.client.HTTPSConnection(ip, proxy.server_port, timeout=10, context=tls)

                exercise(host, desktop, env, workspace, remote_port, model.server_port,
                         origin=origin, tls_connection=connect_tls)
                print("PASS: pairing, detach, reconnect, one winning answer and revocation over verified LAN HTTPS", flush=True)
        else:
            stopped = threading.Event()
            for _ in range(600):
                if (root/'stop').exists():
                    break
                stopped.wait(1)
    except KeyboardInterrupt:
        pass
    finally:
        if desktop and desktop.poll() is None:
            desktop.terminate()
            desktop.wait(timeout=10)
        try:
            host.close()
        finally:
            host.kill()
        proxy.shutdown()
        model.shutdown()
