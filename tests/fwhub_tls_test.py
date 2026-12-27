# SPDX-License-Identifier: MIT
"""Exercise the production C TLS engine, using ordinary host sockets only as its transport.

Pass --live for public-host handshakes. Does not request the catalogue or firmware packages.
"""
import ctypes as C
import os
from pathlib import Path
import select
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
subprocess.run([sys.executable,'tools/fwhub_tls_host.py'],check=True)
lib=C.CDLL(str((Path('build/host/fwhub-tls')/('tls.dylib' if sys.platform=='darwin' else 'tls.so')).resolve()))
lib.fh_tls_start.argtypes=[C.c_char_p,C.c_uint32,C.c_void_p]
lib.fh_tls_buf.argtypes=[C.c_uint32,C.POINTER(C.c_size_t)];lib.fh_tls_buf.restype=C.c_void_p
lib.fh_tls_ack.argtypes=[C.c_uint32,C.c_size_t]
def handshake(connect_host,port,server_name,clock,request=b'GET / HTTP/1.1\r\nHost: github.com\r\nConnection: close\r\n\r\n'):
    with socket.create_connection((connect_host,port),timeout=10)as sock:
        sock.setblocking(False);entropy=C.create_string_buffer(os.urandom(32));assert lib.fh_tls_start(server_name.encode(),clock,entropy)
        sent=0;received=bytearray();start=time.monotonic()
        try:
            while time.monotonic()-start<20:
                state=lib.fh_tls_state()
                if state&1:return False,lib.fh_tls_error(),bytes(received)
                for flag in (2,4,8,16):
                    if not state&flag:continue
                    n=C.c_size_t();ptr=lib.fh_tls_buf(flag,C.byref(n))
                    if not ptr or not n.value:continue
                    used=0
                    if flag==2:
                        try:used=sock.send(C.string_at(ptr,n.value))
                        except BlockingIOError:pass
                    elif flag==4:
                        try:
                            b=sock.recv(n.value)
                            if not b:return False,-1,bytes(received)
                            C.memmove(ptr,b,len(b));used=len(b)
                        except BlockingIOError:pass
                    elif flag==8:
                        used=min(n.value,len(request)-sent);C.memmove(ptr,request[sent:sent+used],used);sent+=used
                    else:
                        received.extend(C.string_at(ptr,n.value));used=n.value
                    if used:lib.fh_tls_ack(flag,used)
                if b'\r\n\r\n' in received:return True,0,bytes(received)
                select.select([sock],[],[],.005)
            raise AssertionError('TLS timed out')
        finally:lib.fh_tls_clear()
# A locally served self-signed certificate must not be trusted by the production root set.
with tempfile.TemporaryDirectory(prefix='fwhub-tls-')as d:
    d=Path(d);key=d/'key.pem';cert=d/'cert.pem'
    subprocess.run(['openssl','req','-x509','-newkey','rsa:2048','-nodes','-keyout',key,'-out',cert,'-days','1','-subj','/CN=localhost'],capture_output=True,check=True)
    context=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER);context.load_cert_chain(cert,key)
    listener=socket.socket();listener.bind(('127.0.0.1',0));listener.listen(1)
    def serve():
        try:
            conn,_=listener.accept()
            with conn:
                try:
                    with context.wrap_socket(conn,server_side=True)as wrapped:wrapped.recv(4096)
                except (ssl.SSLError,ConnectionError):pass
        finally:listener.close()
    t=threading.Thread(target=serve,daemon=True);t.start()
    ok,code,_=handshake('127.0.0.1',listener.getsockname()[1],'localhost',int(time.time()))
    assert not ok and code>0,(ok,code);t.join(timeout=5)
    print(f'TLS untrusted certificate rejected ({code})')
if '--live' in sys.argv:
    for host in ('thefirmwarehub.com','github.com','api.github.com','release-assets.githubusercontent.com'):
        ok,code,response=handshake(host,443,host,int(time.time()))
        assert ok,(host,code,response[:80]);print(f'TLS {host}: verified')
    for name,clock in [('wrong.invalid',int(time.time())),('github.com',946684800)]:
        ok,code,_=handshake('github.com',443,name,clock)
        assert not ok and code>0,(name,clock,code);print(f'TLS bad name/time rejected ({code})')
