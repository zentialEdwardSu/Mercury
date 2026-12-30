const std = @import("std");
const Build = std.Build;
const Run = Build.Step.Run;
const Path = Build.LazyPath;

pub fn build(b: *Build) !void {
    const tests = b.step("test", "Run the GTK host tests on Linux");
    for ([_][]const u8{ "mock", "test-inbox", "test-kpm" }) |name| {
        const cc = b.addSystemCommand(&.{"cc"});
        cc.addArgs(&c_flags);
        cc.addFileArg(b.path(b.fmt("ui-gtk/{s}.c", .{name})));
        cc.addFileInput(b.path("ui-gtk/main.c"));
        uiInputs(b, cc);
        cc.addArgs(&.{ "-ldl", "-o" });
        const run = Run.create(b, name);
        run.addFileArg(cc.addOutputFileArg(name));
        tests.dependOn(&run.step);
    }

    const decoder = b.step("jxr", "Rebuild the pinned static JPEG XR decoder");
    if (b.option([]const u8, "jxr-source", "Verified jxrlib source tree")) |source| {
        decoder.dependOn(&b.addInstallFile(jxr(b, source), "mercury-jxr").step);
    } else decoder.dependOn(&b.addFail("Pass -Djxr-source or use python build.py jxr").step);

    const sdk = b.option([]const u8, "peer-sdk", "Cargo checkout of peer-connection") orelse {
        b.getInstallStep().dependOn(&b.addFail("Pass -Dpeer-sdk or use python build.py kindle").step);
        return;
    };
    const native: Path = .{ .cwd_relative = b.pathJoin(&.{ sdk, "native", "kindle" }) };
    const hash = b.addSystemCommand(&.{ b.graph.zig_exe, "build-obj" });
    hash.addFileArg(native.path(b, "library_hash.zig"));
    hash.addArgs(&.{ "-target", "thumb-linux-gnueabihf.2.35", "-mcpu", "cortex_a7", "-lc", "-O", "ReleaseSmall", "-fPIC" });

    const ble = firmwareCompiler(b);
    for ([_][]const u8{ "helper.c", "beacon.c", "ace_runtime.c", "gatt.c", "ipc.c" }) |file|
        ble.addFileArg(native.path(b, file));
    for ([_][]const u8{ "ace_bt_abi.h", "beacon.h", "ace_runtime.h", "gatt.h", "ipc.h" }) |file|
        ble.addFileInput(native.path(b, file));
    ble.addFileArg(hash.addPrefixedOutputFileArg("-femit-bin=", "library_hash.o"));
    ble.addArg("-ldl");
    installProgram(b, ble, "mercury-ble");

    const official = b.option(bool, "distribution", "Build the distribution package") orelse false;
    const ui = firmwareCompiler(b);
    if (official) ui.addArg("-DMERCURY_DISTRIBUTION=1");
    ui.addFileArg(b.path("ui-gtk/main.c"));
    uiInputs(b, ui);
    ui.addArg("-ldl");
    installProgram(b, ui, "mercury-ui");
    try share(b, official);
}

const c_flags = [_][]const u8{ "-std=c11", "-Wall", "-Wextra", "-Werror", "-O2" };

fn uiInputs(b: *Build, cc: *Run) void {
    // The host tests include main.c directly.
    for ([_][]const u8{ "edition.h", "ui-gtk/gtk_abi.h", "ui-gtk/packet.h", "ui-gtk/strings.h", "ui-gtk/kpm.h", "ui-gtk/preferences.h", "ui-gtk/picker.h", "ui-gtk/settings.h" }) |header|
        cc.addFileInput(b.path(header));
}

fn firmwareCompiler(b: *Build) *Run {
    const cc = b.addSystemCommand(&.{ b.graph.zig_exe, "cc", "-target", "arm-linux-gnueabihf.2.35", "-mcpu=cortex_a7" });
    cc.addArgs(&c_flags);
    cc.addArgs(&.{ "-g0", "-Wl,--strip-debug,-z,relro,-z,now" });
    return cc;
}

fn installProgram(b: *Build, link: *Run, name: []const u8) void {
    link.addArg("-o");
    b.getInstallStep().dependOn(&b.addInstallFile(link.addOutputFileArg(name), name).step);
}

fn armObject(b: *Build, input: Path, name: []const u8, is_c: bool, official: bool) Path {
    const cc = b.addSystemCommand(&.{ "clang", "--target=armv7-linux-gnueabihf", "-mcpu=cortex-a7", "-marm", "-c" });
    if (is_c) {
        if (official) cc.addArg("-DMERCURY_DISTRIBUTION=1");
        cc.addArgs(&.{ "-Os", "-fPIE", "-Wall", "-Wextra", "-Werror", "-fno-builtin" });
        for ([_][]const u8{ "edition.h", "share/watch.h", "share/source.h", "share/handoff.h" }) |header|
            cc.addFileInput(b.path(header));
    }
    cc.addFileArg(input);
    cc.addArg("-o");
    return cc.addOutputFileArg(b.fmt("{s}.o", .{name}));
}

// Build link-only symbol tables from the overlay's C declarations. Only the
// firmware SONAMEs are recorded in the executable; the reader supplies the DSOs.
fn share(b: *Build, official: bool) !void {
    const link = b.addSystemCommand(&.{ "ld.lld", "-pie", "-s", "-z", "now", "-z", "relro", "-z", "noexecstack", "--dynamic-linker=/lib/ld-linux-armhf.so.3" });
    link.addFileArg(armObject(b, b.path("share/entry.s"), "entry", false, false));
    link.addFileArg(armObject(b, b.path("share/floating.c"), "floating", true, official));

    const libs = [_][2][]const u8{
        .{ "sqlite3_", "libsqlite3.so.0" },      .{ "gtk_", "libgtk-x11-2.0.so.0" },
        .{ "gdk_", "libgdk-x11-2.0.so.0" },      .{ "atk_", "libatk-1.0.so.0" },
        .{ "cairo_", "libcairo.so.2" },          .{ "pango_cairo_", "libpangocairo-1.0.so.0" },
        .{ "pango_", "libpango-1.0.so.0" },      .{ "X", "libX11.so.6" },
        .{ "g_signal_", "libgobject-2.0.so.0" }, .{ "g_object_", "libgobject-2.0.so.0" },
        .{ "g_", "libglib-2.0.so.0" },           .{ "", "libc.so.6" },
    };
    // Clang can emit memset for zero-initialized XEvent values even with -fno-builtin.
    const declarations = "extern int __libc_start_main();\n" ++
        "extern void *memset(void *, int, unsigned int);\n" ++
        @embedFile("share/floating.c") ++ "\n" ++
        @embedFile("share/watch.h") ++ "\n" ++ @embedFile("share/source.h") ++ "\n" ++ @embedFile("share/handoff.h");
    var stubs = std.StringArrayHashMap(std.ArrayList(u8)).init(b.allocator);
    var lines = std.mem.tokenizeScalar(u8, declarations, '\n');
    while (lines.next()) |line| {
        if (!std.mem.startsWith(u8, line, "extern ")) continue;
        const end = std.mem.indexOfScalar(u8, line, '(') orelse continue;
        const symbol = line[std.mem.lastIndexOfAny(u8, line[0..end], " *").? + 1 .. end];
        for (libs) |lib| {
            if (!std.mem.startsWith(u8, symbol, lib[0])) continue;
            const item = try stubs.getOrPut(lib[1]);
            if (!item.found_existing) item.value_ptr.* = .empty;
            try item.value_ptr.print(b.allocator, ".global {s}\n.type {s},%function\n{s}: bx lr\n", .{ symbol, symbol, symbol });
            break;
        }
    }
    const sources = b.addWriteFiles();
    for (stubs.keys(), stubs.values()) |lib, stub| {
        const source = sources.add(b.fmt("{s}.s", .{lib}), stub.items);
        const dso = b.addSystemCommand(&.{ "ld.lld", "-shared", "-soname", lib });
        dso.addFileArg(armObject(b, source, lib, false, false));
        dso.addArg("-o");
        link.addFileArg(dso.addOutputFileArg(lib));
    }
    installProgram(b, link, "mercury-share");
}

fn jxr(b: *Build, source: []const u8) Path {
    const root: Path = .{ .cwd_relative = source };
    const cc = b.addSystemCommand(&.{ b.graph.zig_exe, "cc", "-target", "arm-linux.4.9-musleabihf", "-mcpu=cortex_a7", "-std=gnu11", "-O2", "-g0", "-static", "-s", "-ffunction-sections", "-fdata-sections", "-Wl,--gc-sections", b.fmt("-ffile-prefix-map={s}=.", .{source}), "-D__ANSI__", "-DNDEBUG", "-DDISABLE_PERF_MEASUREMENT" });
    for ([_][]const u8{ ".", "common/include", "image/sys", "jxrgluelib", "jxrtestlib" }) |dir| {
        cc.addArg("-I");
        cc.addDirectoryArg(root.path(b, dir));
    }
    const files = [_][]const u8{
        "image/sys/adapthuff.c",
        "image/sys/image.c",
        "image/sys/strcodec.c",
        "image/sys/strPredQuant.c",
        "image/sys/strTransform.c",
        "image/sys/perfTimerANSI.c",
        "image/sys/memory_lim.c",
        "image/decode/decode.c",
        "image/decode/postprocess.c",
        "image/decode/segdec.c",
        "image/decode/strdec.c",
        "image/decode/strInvTransform.c",
        "image/decode/strPredQuantDec.c",
        "image/decode/JXRTranscode.c",
        "image/encode/encode.c",
        "image/encode/segenc.c",
        "image/encode/strenc.c",
        "image/encode/strFwdTransform.c",
        "image/encode/strPredQuantEnc.c",
        "jxrgluelib/JXRGlue.c",
        "jxrgluelib/JXRMeta.c",
        "jxrgluelib/JXRGluePFC.c",
        "jxrgluelib/JXRGlueJxr.c",
        "jxrtestlib/JXRTest.c",
        "jxrtestlib/JXRTestBmp.c",
        "jxrtestlib/JXRTestHdr.c",
        "jxrtestlib/JXRTestPnm.c",
        "jxrtestlib/JXRTestTif.c",
        "jxrtestlib/JXRTestYUV.c",
        "jxrencoderdecoder/JxrDecApp.c",
    };
    for (files) |file| cc.addFileArg(root.path(b, file));
    cc.addArgs(&.{ "-lm", "-o" });
    return cc.addOutputFileArg("mercury-jxr");
}
