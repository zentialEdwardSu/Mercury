"""Build an ARMv7 HF GTK2 client with Windows LLVM, without a copy of Kindle OS."""
from pathlib import Path
import argparse
import re
import shutil
import subprocess
import tempfile

root = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("variant", nargs="?", default="floating", choices=["floating", "receiver", "channel"])
parser.add_argument("--output", type=Path, help="Write directly to a staging directory")
args = parser.parse_args()
variant = args.variant
out = {"floating":"mercury-share", "receiver":"ks-receiver", "channel":"ks-channel"}[variant]
output = args.output.resolve() if args.output else root / out
source = root / (variant + ".c")
target = ["clang", "--target=armv7-linux-gnueabihf", "-mcpu=cortex-a7", "-marm", "-c"]


def run(*cmd):
    subprocess.run([shutil.which(cmd[0]) or cmd[0], *cmd[1:]], check=True)


# Standard glibc ARM entry: pass main, argc, argv, init, fini, rtld_fini, stack_end.
startup = """
.text
.global _start
.type _start,%function
_start:
    mov fp, #0
    mov lr, #0
    pop {r1}
    mov r2, sp
    push {r2}
    push {r0}
    mov r3, #0
    push {r3}
    ldr r0, 2f
1:  add r0, pc, r0
    bl __libc_start_main
    udf #0
2:  .word main - (1b + 8)
"""
with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
    d = Path(tmp)
    (d / "entry.s").write_text(startup, encoding="ascii")
    run(*target, d / "entry.s", "-o", d / "entry.o")
    run(*target, "-Os", "-fPIE", "-Wall", "-Wextra", "-Werror", "-fno-builtin",
        source, "-o", d / "channel.o")
    # Link-only symbol tables for the GTK2 and glibc SONAMEs on the reader.
    # None of these files are shipped. The reader supplies its own shared libraries.
    libs = {"libc.so.6": ["__libc_start_main"], "libgtk-x11-2.0.so.0": [],
            "libglib-2.0.so.0": [], "libgobject-2.0.so.0": []}
    declarations = source.read_text(encoding="utf8")
    if variant=="floating":
        libs["libX11.so.6"] = []
        libs["libgdk-x11-2.0.so.0"] = []
        libs["libatk-1.0.so.0"] = []
        libs["libcairo.so.2"] = []
        libs["libpangocairo-1.0.so.0"] = []
        libs["libpango-1.0.so.0"] = []
        declarations += (root / "watch.h").read_text(encoding="utf8")
        declarations += (root / "source.h").read_text(encoding="utf8")
        declarations += (root / "handoff.h").read_text(encoding="utf8")
        libs["libsqlite3.so.0"] = []
    for name in re.findall(r"^extern [^(\n]+?\b(\w+)\(", declarations, re.M):
        lib = ("libsqlite3.so.0" if name.startswith("sqlite3_") else
               "libgtk-x11-2.0.so.0" if name.startswith("gtk_") else
               "libgdk-x11-2.0.so.0" if name.startswith("gdk_") else
               "libatk-1.0.so.0" if name.startswith("atk_") else
               "libcairo.so.2" if name.startswith("cairo_") else
               "libpangocairo-1.0.so.0" if name.startswith("pango_cairo_") else
               "libpango-1.0.so.0" if name.startswith("pango_") else
               "libX11.so.6" if name.startswith("X") else
               "libgobject-2.0.so.0" if name.startswith(("g_signal_","g_object_")) else
               "libglib-2.0.so.0" if name.startswith("g_") else "libc.so.6")
        libs[lib].append(name)
    libs = {lib: symbols for lib, symbols in libs.items() if symbols}
    for lib, symbols in libs.items():
        asm = "".join(f".global {s}\n.type {s},%function\n{s}: bx lr\n" for s in symbols)
        (d / "imports.s").write_text(asm, encoding="ascii")
        run(*target, d / "imports.s", "-o", d / "imports.o")
        run("ld.lld", "-shared", "-soname", lib, d / "imports.o", "-o", d / lib)
    run("ld.lld", "-pie", "-s", "-z", "now", "-z", "relro", "-z", "noexecstack",
        "--dynamic-linker=/lib/ld-linux-armhf.so.3", d / "entry.o", d / "channel.o",
        *(d / lib for lib in libs), "-o", output)
