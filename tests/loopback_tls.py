"""A throwaway certificate authority and server certificate for 127.0.0.1."""
import shutil
import ssl
import subprocess


def make_certs(root):
    """Writes ca.crt, cert and key into `root`."""
    openssl = shutil.which('openssl')

    def run(*args):
        subprocess.run([openssl, *args], cwd=root, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    run('req', '-x509', '-nodes', '-newkey', 'ec',
        '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-days', '1',
        '-keyout', 'ca.key', '-out', 'ca.crt', '-subj', '/CN=Omamail Test CA',
        '-addext', 'basicConstraints=critical,CA:TRUE',
        '-addext', 'keyUsage=critical,keyCertSign')
    (root / 'leaf.ext').write_text(
        'basicConstraints=critical,CA:FALSE\n'
        'keyUsage=critical,digitalSignature\n'
        'extendedKeyUsage=serverAuth\n'
        'subjectAltName=IP:127.0.0.1\n'
    )
    run('req', '-nodes', '-newkey', 'ec',
        '-pkeyopt', 'ec_paramgen_curve:prime256v1',
        '-keyout', 'key', '-out', 'cert.csr', '-subj', '/CN=127.0.0.1')
    run('x509', '-req', '-in', 'cert.csr',
        '-CA', 'ca.crt', '-CAkey', 'ca.key', '-CAcreateserial',
        '-out', 'cert', '-days', '1', '-extfile', 'leaf.ext')


def server_context(root):
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(root / 'cert', root / 'key')
    return tls
