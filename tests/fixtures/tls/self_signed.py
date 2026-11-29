import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile


def test_certificate(horde, directory, bits):
    cert = directory / f"rsa-{bits}.pem"
    key = directory / f"rsa-{bits}-key.pem"
    subprocess.run(
        [
            "openssl", "req", "-new", "-x509", "-newkey", f"rsa:{bits}",
            "-nodes", "-sha256", "-days", "1", "-subj", "/CN=127.0.0.1",
            "-addext", "subjectAltName=IP:127.0.0.1",
            "-addext", "basicConstraints=critical,CA:FALSE",
            "-keyout", key, "-out", cert,
        ],
        check=True, stdout=subprocess.DEVNULL,
    )
    server_tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    # The fixture server must present the 1024-bit key so Horde can reject it.
    server_tls.set_ciphers("DEFAULT:@SECLEVEL=0")
    server_tls.load_cert_chain(cert, key)

    # Apply the trust override to the Horde subprocess only.
    env = dict(
        os.environ, SSL_CERT_FILE=str(cert), NO_PROXY="127.0.0.1", no_proxy="127.0.0.1"
    )
    env.pop("SSL_CERT_DIR", None)
    with socket.create_server(("127.0.0.1", 0)) as listener:
        listener.settimeout(5)
        port = listener.getsockname()[1]
        with subprocess.Popen(
            [horde, "-n", "1", "-c", "1", "--timeout", "5", "--json",
             f"https://127.0.0.1:{port}/"],
            env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        ) as client:
            connection, _ = listener.accept()
            with connection:
                connection.settimeout(5)
                if bits == 2048:
                    with server_tls.wrap_socket(connection, server_side=True) as stream:
                        with stream.makefile("rb") as request:
                            assert request.readline().startswith(b"GET / HTTP/1.1")
                            while request.readline() not in (b"\r\n", b""):
                                pass
                        stream.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                else:
                    try:
                        with server_tls.wrap_socket(connection, server_side=True):
                            raise AssertionError("Horde accepted a trusted RSA-1024 certificate")
                    except ssl.SSLError as error:
                        assert error.reason in (
                            "TLSV1_ALERT_DECRYPT_ERROR",
                            "SSLV3_ALERT_BAD_CERTIFICATE",
                        ), error

            stdout, stderr = client.communicate(timeout=5)
            assert client.returncode == 0, stderr

    report = json.loads(stdout)
    if bits == 2048:
        assert report["status_codes"] == {"200": 1} and report["failed"] == 0, report
    else:
        assert report["failure_details"]["connection"] == 1, report


with tempfile.TemporaryDirectory(prefix="horde-tls-") as directory:
    for bits in (2048, 1024):
        test_certificate(sys.argv[1], Path(directory), bits)
