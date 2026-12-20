"""CNI site credential input and optional C-Gate 3.4.0.2001 reference adapter.

No vendor code is bundled. Only the pinned codec is loaded, never the daemon.
"""
from contextlib import contextmanager, nullcontext
import getpass
import hashlib
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import zipfile

JAR_SHA256 = "3ec483945102b1355e06163e3ec964797629eb1c5aa50a525f859e5f14ced630"
SOURCE_SHA256 = "2224be41eed1c399eff638288b05734fd8d4e8f6a97430023dd65674a215e0f7"
BRIDGE = """
import java.io.DataInputStream;
public final class CniEncoder {
    public static void main(String[] args) throws Exception {
        DataInputStream in = new DataInputStream(System.in);
        byte[] key = in.readNBytes(32);
        long sequence = Integer.toUnsignedLong(in.readInt());
        byte[] message = in.readAllBytes();
        System.out.write(new oa().a(key, sequence, message, message.length));
        System.out.flush();
    }
}
"""


def _invoke(argv, root, data=b""):
    try:
        return subprocess.run(argv, cwd=root, input=data, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, timeout=20, check=True).stdout
    except (OSError, subprocess.SubprocessError) as error:
        raise ValueError("Local C-Gate encoder failed. Check the JDK and vendor version") from error


def _prepare(path, root):
    source = Path(path)
    inputs = ["CniEncoder.java"]
    if source.stat().st_size > 32 * 1024 * 1024:
        raise ValueError("Expected a C-Gate JAR or the original research tar file")
    if source.suffix.lower() == ".jar":
        with source.open("rb") as handle:
            if hashlib.file_digest(handle, "sha256").hexdigest() != JAR_SHA256:
                raise ValueError("Expected the pinned C-Gate 3.4.0.2001 JAR")
            with zipfile.ZipFile(handle) as jar:
                (root / "oa.class").write_bytes(jar.read("oa.class"))
    else:
        # Read the exact case-sensitive entry. Extracting the entire tree on
        # macOS can overwrite oa.java with an unrelated class named oA.java.
        try:
            with tarfile.open(source, "r:") as archive:
                member = archive.getmember("./oa.java")
                if not member.isfile() or member.size > 256000:
                    raise ValueError("Invalid C-Gate source member")
                content = archive.extractfile(member).read()
        except (KeyError, tarfile.TarError) as error:
            raise ValueError("Expected the pinned C-Gate research archive") from error
        if hashlib.sha256(content).hexdigest() != SOURCE_SHA256:
            raise ValueError("Unrecognised C-Gate research codec")
        # CFR emits invalid casts in an unused private string convenience overload.
        start = content.index(b"    private String a(String object,")
        end = content.index(b"    private static byte[] a(String string)", start)
        (root / "oa.java").write_bytes(content[:start] + content[end:])
        inputs.append("oa.java")
    (root / "CniEncoder.java").write_text(BRIDGE, encoding="ascii")
    _invoke(["javac", "-proc:none", "-cp", ".", *inputs], root)


def read_password(stdin, prompt):
    if stdin:
        line = sys.stdin.readline(258)
        if not line:
            raise ValueError("Missing password input. Use an explicit empty line for a blank password")
        password = line.removesuffix("\n").removesuffix("\r")
    else:
        if not sys.stdin.isatty():
            raise ValueError("Use --password-stdin with a non-interactive terminal")
        password = getpass.getpass(prompt)
    if len(password) > 255 or any(not 32 <= ord(c) <= 126 for c in password):
        raise ValueError("Only printable ASCII site passwords are supported")
    return password.encode("ascii")


@contextmanager
def site_encoder(path, stdin=False):
    with (tempfile.TemporaryDirectory(prefix="cbus-cni-") if path else nullcontext()) as temp:
        if path:
            root = Path(temp)
            _prepare(path, root)
        password = read_password(stdin, "Current CNI site password: ")
        key = hashlib.sha256(password).digest()

        def encode(sequence, message):
            if not path:
                from .cni_t32 import encode as native_encode
                return native_encode(key, sequence, message)
            return _invoke(["java", "-cp", ".", "CniEncoder"], root, key + sequence + message)

        yield encode
