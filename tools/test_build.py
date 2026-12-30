#!/usr/bin/env python3
"""Exercise source staging and Cargo-owned object packaging without compiling."""
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import tempfile
import tomllib
from types import SimpleNamespace
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("buildins", Path(__file__).with_name("build.py"))
build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(build)


class BuildInputs(unittest.TestCase):
    def test_native_entry_recognizes_target_active_attributes_and_rejects_other_cfgs(self):
        for source in (
            '#![no_std]\nfn main() {}\n',
            '#![cfg_attr(target_os = "trueos", no_std)]\nfn main() {}\n',
            '#![cfg_attr(\n target_os = "trueos",\n no_std,\n)]\nfn main() {}\n',
        ):
            self.assertTrue(build.native_no_std_entry(source), source)
        for source in (
            '// #![no_std]\nfn main() {}\n',
            '#![cfg_attr(target_os = "linux", no_std)]\nfn main() {}\n',
            '#![cfg_attr(test, no_std)]\nfn main() {}\n',
        ):
            self.assertFalse(build.native_no_std_entry(source), source)

    def test_native_selection_filters_owned_apps_and_leaves_default_manifest_intact(self):
        original = (build.ROOT / "buildins.json").read_bytes()
        names, manifest = build.selected_manifest(True)
        self.assertEqual(set(names), set(build.NATIVE_CORE_ALLOC_BUILTINS))
        self.assertEqual(json.loads(manifest)["buildins"], names)
        self.assertEqual((build.ROOT / "buildins.json").read_bytes(), original)
        self.assertEqual(build.selected_manifest(), (json.loads(original)["buildins"], original))

    def test_native_selection_rejects_std_regression_before_build(self):
        with patch.object(build, "settings", return_value=(None, None, True, [], {})):
            with self.assertRaisesRegex(ValueError, "native-only selection now requires std"):
                build.selected_manifest(True)

    def test_ready_checks_reject_cross_selection_cache_and_unselected_packages(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            names, manifest = build.selected_manifest(True)
            ready = {"profile": "release", "sources": "test", "native_only": True,
                     "packages": dict.fromkeys(names, "unused"), "database": {}}
            (output / "ready.json").write_text(json.dumps(ready))
            (output / "buildins.json").write_bytes(manifest)
            with patch.object(build, "source_digest", return_value="test"):
                with self.assertRaisesRegex(ValueError, "do not match buildins.json"):
                    build.check_ready(output, Path(directory), "release")
                ready["packages"]["unselected-test-entry"] = "unused"
                (output / "ready.json").write_text(json.dumps(ready))
                with self.assertRaisesRegex(ValueError, "do not match buildins.json"):
                    build.check_ready(output, Path(directory), "release", True)

    def test_native_target_keeps_object_abi_without_unix_or_musl_platform_cfgs(self):
        legacy = json.loads((build.ROOT / "tools/trueos-object.json").read_text())
        native = json.loads((build.ROOT / "tools/trueos-object-native.json").read_text())
        self.assertNotIn("target-family", native)
        self.assertNotIn("env", native)
        self.assertEqual(native, {key: value for key, value in legacy.items()
                                  if key not in {"target-family", "env"}})

    def test_object_targets_use_the_kernel_x86_64_v3_baseline(self):
        for name in ("trueos-object.json", "trueos-object-native.json"):
            target = json.loads((build.ROOT / "tools" / name).read_text())
            self.assertEqual(target["cpu"], "x86-64-v3")
            self.assertEqual(target["features"], "+sha,+pclmulqdq")
            self.assertEqual(target["max-atomic-width"], 128)

    def test_only_audited_core_alloc_apps_select_the_native_target(self):
        names = json.loads((build.ROOT / "buildins.json").read_text())["buildins"]
        admitted = {"apps", "backup", "commander", "edit", "hull", "img", "os", "paper", "share", "ssh", "termdir", "trauma"}
        self.assertEqual(set(build.NATIVE_CORE_ALLOC_BUILTINS), admitted)
        for name in names:
            needs_std = build.settings(name)[2]
            expected = "trueos-object-native.json" if name in admitted else "trueos-object.json"
            self.assertEqual(build.object_target(name, needs_std).name, expected, name)
        self.assertEqual(build.object_target("unreviewed-no-std-app", False).name, "trueos-object.json")

    def test_native_core_alloc_admission_rejects_an_entry_that_now_requires_std(self):
        with self.assertRaisesRegex(ValueError, "native core/alloc builtin now requires std"):
            build.object_target("img", True)

    def test_rust_safety_qualifiers_preserve_cabi_contracts(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "abi.rs"
            path.write_text('unsafe extern "C" { pub fn trueos_cabi_status(id: u32) -> i32; }')
            original = build.cabi_contracts(path)
            for qualifier in ("safe ", "unsafe "):
                path.write_text(
                    'unsafe extern "C" { pub ' + qualifier
                    + 'fn trueos_cabi_status(id: u32) -> i32; }')
                self.assertEqual(build.cabi_contracts(path), original)
            path.write_text('unsafe extern "C" { pub safe fn trueos_cabi_status(id: u64) -> i32; }')
            self.assertNotEqual(build.cabi_contracts(path), original)

    def test_dependency_tables_are_rebased_after_the_trauma_move(self):
        manifest = build.ROOT / "trauma/Cargo.toml"
        with tempfile.TemporaryDirectory() as directory:
            staged = Path(directory) / "sources/trauma/Cargo.toml"
            doc = tomllib.loads(build.staged_manifest(staged, manifest).decode())
            groups = [doc["dependencies"], doc["dev-dependencies"]]
            groups.extend(target.get("dependencies", {}) for target in doc["target"].values())
            for group in groups:
                for name, spec in group.items():
                    if isinstance(spec, dict) and "path" in spec:
                        self.assertTrue(Path(spec["path"]).is_absolute(), name)
                        self.assertTrue((Path(spec["path"]) / "Cargo.toml").is_file(), name)

    def test_retired_packages_are_removed_without_touching_current_apps(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            (output / "dist").mkdir()
            for name in ("hyper.bp", "trauma.bp", "receipt.json"):
                (output / "dist" / name).write_text(name)
            build.prune_obsolete_packages(output, ["trauma"])
            self.assertFalse((output / "dist/hyper.bp").exists())
            self.assertTrue((output / "dist/trauma.bp").exists())
            self.assertTrue((output / "dist/receipt.json").exists())

    def test_declared_app_features_do_not_become_trueos_api_features(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / "example"
            (app / "src").mkdir(parents=True)
            (app / "Cargo.toml").write_text(
                '[package]\nname="example"\nversion="0.1.0"\n[features]\nide=[]\n')
            (app / "src/main.rs").write_text(
                '// trueos-blueprint: features = ["ide", "spirit"]\nfn main() {}\n')
            original_root, build.ROOT = build.ROOT, root
            self.addCleanup(setattr, build, "ROOT", original_root)
            features = build.settings("example")[3]
            self.assertIn("ide", features)
            self.assertIn("trueos/spirit", features)
            self.assertNotIn("trueos/ide", features)

    def test_explicit_native_runtime_does_not_inject_std_runtime_or_network_features(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / "example"
            (app / "src").mkdir(parents=True)
            (app / "Cargo.toml").write_text(
                '[package]\nname="example"\nversion="0.1.0"\n'
                '[dependencies]\ntrueos={path="sdk",features=["native-runtime"]}\n')
            (app / "src/main.rs").write_text(
                '#![no_std]\nuse trueos::{runtime,task};\n'
                '// Native networking features must be explicit, never std injection.\n'
                '// tokio::net\nfn main() {}\n')
            with patch.object(build, "ROOT", root):
                _, _, needs_std, features, _ = build.settings("example")
            self.assertFalse(needs_std)
            self.assertIn("trueos/native-runtime", features)
            self.assertIn("trueos/default-panic-handler", features)
            self.assertNotIn("trueos/tokio-runtime", features)
            self.assertNotIn("trueos/tokio-net-probe", features)
            manifest = app / "Cargo.toml"
            manifest.write_text(manifest.read_text().replace('["native-runtime"]', '["native-net"]'))
            with patch.object(build, "ROOT", root):
                _, _, needs_std, features, _ = build.settings("example")
            self.assertFalse(needs_std)
            self.assertIn("trueos/native-runtime", features)
            self.assertNotIn("trueos/tokio-runtime", features)
            self.assertNotIn("trueos/tokio-net-probe", features)
            manifest.write_text(manifest.read_text().replace('["native-net"]', '["native-net","tokio-runtime"]'))
            with patch.object(build, "ROOT", root), self.assertRaisesRegex(ValueError, "cannot be combined"):
                build.settings("example")

    def test_runtime_without_explicit_native_selection_keeps_std_policy(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / "example"
            (app / "src").mkdir(parents=True)
            (app / "Cargo.toml").write_text('[package]\nname="example"\nversion="0.1.0"\n')
            (app / "src/main.rs").write_text('#![no_std]\nfn main() { runtime(); }\n')
            with patch.object(build, "ROOT", root):
                _, _, needs_std, features, _ = build.settings("example")
            self.assertTrue(needs_std)
            self.assertIn("trueos/tokio-runtime", features)

    def test_staging_keeps_unchanged_mtimes_and_tracks_edits_and_deletions(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / "example"
            (app / "src").mkdir(parents=True)
            manifest = app / "Cargo.toml"
            manifest.write_text('[package]\nname="paper"\nversion="0.1.0"\n[dependencies]\ntrueos={workspace=true}\n')
            source = app / "src/main.rs"
            # A comment mentioning no_main must never suppress the real entry shim.
            source.write_text('// consider #![no_main]\nfn main() {}\n')
            removed = app / "src/old.rs"
            removed.write_text("// old\n")
            original_root, build.ROOT = build.ROOT, root
            self.addCleanup(setattr, build, "ROOT", original_root)
            output = root / "output"
            staged = build.stage_app("example", output, manifest, source)
            entry = staged.parent / "src/main.rs"
            self.assertTrue(entry.read_text().startswith("#![no_main]\n"))
            self.assertIn('fn _start()', entry.read_text())
            self.assertIn('trueos::entry::finish()', entry.read_text())
            self.assertNotIn('fn exit(', entry.read_text())
            before = (staged.stat().st_mtime_ns, entry.stat().st_mtime_ns)
            build.stage_app("example", output, manifest, source)
            self.assertEqual(before, (staged.stat().st_mtime_ns, entry.stat().st_mtime_ns))
            source.write_text(source.read_text() + "// changed\n")
            removed.unlink()
            build.stage_app("example", output, manifest, source)
            self.assertEqual(before[0], staged.stat().st_mtime_ns)
            self.assertIn("// changed", entry.read_text())
            self.assertFalse((entry.parent / "old.rs").exists())

    def test_native_staging_requires_real_no_std_and_finishes_without_c_exit(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            manifest, source, _, _, _ = build.settings("img")
            staged = build.stage_app("img", output, manifest, source)
            entry = (staged.parent / source.relative_to(manifest.parent)).read_text()
            self.assertIn("#![no_std]", entry)
            self.assertIn("trueos::entry::finish()", entry)
            self.assertNotIn("fn exit(", entry)
            invalid = output / "invalid.rs"
            invalid.write_text("// #![no_std]\nfn main() {}\n")
            with self.assertRaisesRegex(ValueError, "entry must declare #!\\[no_std\\]"):
                build.stage_app("img", output, manifest, invalid)


@unittest.skipUnless(shutil.which("patch"), "std preparation requires the patch utility")
class StdPatch(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.library = self.root / "library"
        self.library.mkdir()
        self.patch = self.root / "trueos.patch"
        self.patch.write_text("--- a/first.rs\n+++ b/first.rs\n@@ -1 +1 @@\n-host first\n+trueos first\n"
                              "--- a/second.rs\n+++ b/second.rs\n@@ -1 +1 @@\n-host second\n+trueos second\n")

    def sources(self, first, second):
        (self.library / "first.rs").write_text(first + "\n")
        (self.library / "second.rs").write_text(second + "\n")

    def snapshot(self):
        return {path.name: (path.read_bytes(), path.stat().st_mtime_ns)
                for path in self.library.iterdir()}

    def test_pristine_sources_are_patched_and_a_second_run_keeps_timestamps(self):
        self.sources("host first", "host second")
        build.apply_std_patch(self.library, self.patch)
        self.assertEqual((self.library / "first.rs").read_text(), "trueos first\n")
        self.assertEqual((self.library / "second.rs").read_text(), "trueos second\n")
        before = self.snapshot()
        build.apply_std_patch(self.library, self.patch)
        self.assertEqual(self.snapshot(), before)

    def test_archived_sources_already_containing_the_patch_are_unchanged(self):
        self.sources("trueos first", "trueos second")
        before = self.snapshot()
        build.apply_std_patch(self.library, self.patch)
        self.assertEqual(self.snapshot(), before)

    def test_partial_patch_is_rejected_without_changing_sources(self):
        # A reverse dry run without --forward can guess the wrong direction
        # for the pristine file and mistakenly accept this mixed state.
        self.sources("trueos first", "host second")
        before = self.snapshot()
        with self.assertRaises(ValueError):
            build.apply_std_patch(self.library, self.patch)
        self.assertEqual(self.snapshot(), before)

    def test_unrecognized_sources_are_rejected_with_patch_diagnostics(self):
        self.sources("unrelated first", "host second")
        before = self.snapshot()
        with self.assertRaises(ValueError) as raised:
            build.apply_std_patch(self.library, self.patch)
        self.assertIn("first.rs", str(raised.exception))
        self.assertEqual(self.snapshot(), before)


class ToolEnvironment(unittest.TestCase):
    def test_dev_build_stays_unoptimized_and_does_not_inherit_kernel_linking(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            installed = root / "installed"
            output = root / "output"
            inherited = {
                "CARGO_PROFILE_DEV_OPT_LEVEL": "3",
                "CARGO_PROFILE_DEV_LTO": "fat",
                "CARGO_PROFILE_DEV_CODEGEN_UNITS": "1",
                "RUSTFLAGS": "-C link-arg=-Tkernel.ld",
                "CARGO_ENCODED_RUSTFLAGS": "-C\x1flink-arg=-Tkernel.ld",
                "CARGO_TARGET_TRUEOS_APP_RUSTFLAGS": "-C link-arg=-Tkernel.ld",
                "CARGO_BUILD_TARGET": "kernel.json",
            }
            with patch.dict(os.environ, inherited, clear=True), \
                 patch.object(build, "capture", side_effect=[str(installed), "commit-hash: " + build.COMMIT]), \
                 patch.object(build, "private_sysroot") as private:
                cargo, binaries, env = build.tool_environment(output, root / "kernel", False)
            self.assertEqual(cargo, installed / "bin/cargo")
            self.assertEqual(binaries, installed / "lib/rustlib/x86_64-unknown-linux-gnu/bin")
            self.assertEqual(env["CARGO_PROFILE_DEV_OPT_LEVEL"], "0")
            self.assertEqual(env["CARGO_PROFILE_DEV_LTO"], "false")
            self.assertEqual(env["CARGO_PROFILE_DEV_CODEGEN_UNITS"], "256")
            self.assertEqual(env["CARGO_PROFILE_DEV_SPLIT_DEBUGINFO"], "off")
            self.assertEqual(env["CARGO_PROFILE_DEV_STRIP"], "none")
            # Builtin release builds get LTO from the shared config passed with
            # --config; the host AppDB helper keeps Cargo's default release LTO.
            self.assertNotIn("CARGO_PROFILE_RELEASE_LTO", env)
            self.assertNotIn("RUSTFLAGS", env)
            self.assertNotIn("CARGO_BUILD_TARGET", env)
            self.assertNotIn("CARGO_TARGET_TRUEOS_APP_RUSTFLAGS", env)
            self.assertNotIn("kernel.ld", env["CARGO_ENCODED_RUSTFLAGS"])
            private.assert_not_called()
            for name in ("libc.a", "libgcc_s.a"):
                self.assertEqual((output / "system-libraries" / name).read_bytes(), b"!<arch>\n")
            self.assertFalse(installed.exists(), "tool preparation must not modify the installed toolchain")


class ReleaseProfile(unittest.TestCase):
    def test_shared_release_profile_optimizes_without_removing_loader_symbols(self):
        config = Path(__file__).with_name("release-profile.toml")
        profile = tomllib.loads(config.read_text())["profile"]["release"]
        self.assertNotIn("opt-level", profile,
                         "the shared profile must preserve apps' existing size optimization")
        self.assertEqual(profile["codegen-units"], 1)
        self.assertEqual(profile["lto"], "fat")
        self.assertEqual(profile["panic"], "abort")
        self.assertFalse(profile["incremental"],
                         "fat LTO with one codegen unit makes incremental compilation ineffective")
        # Keep debug information in Cargo's cached object. The packaging step
        # removes it, while retaining the symbols needed by the TRUEOS loader.
        self.assertEqual(profile["debug"], "full")
        self.assertEqual(profile["split-debuginfo"], "off")
        self.assertEqual(profile["strip"], "none")


class CargoObjects(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.output = self.root / "output"
        self.output.mkdir()
        self.manifest = self.root / "paper/Cargo.toml"
        self.manifest.parent.mkdir()
        self.manifest.write_text('[package]\nname="paper"\nversion="0.1.0"\n')
        self.source = self.manifest.parent / "src/main.rs"
        self.source.parent.mkdir()
        self.source.write_text("#![no_std]\nfn main() {}\n")
        (self.root / "tools").mkdir()
        (self.root / "tools/trueos-object.json").write_text('{"exe-suffix":".o"}\n')
        (self.root / "tools/trueos-object-native.json").write_text('{"exe-suffix":".o"}\n')
        (self.root / "tools/rel-coalesce.ld").write_text("fixture linker recipe\n")
        (self.root / "tools/elf_layout.py").write_text("fixture validator\n")
        self.current = self.output / "cargo/trueos-object/debug/paper.o"
        self.current.parent.mkdir(parents=True)
        self.current.write_bytes(b"current Cargo object")
        self.stale = self.current.parent / "deps/paper-newer-stale.o"
        self.stale.parent.mkdir()
        self.stale.write_bytes(b"stale object must never be selected")
        self.artifacts = [self.artifact([self.current])]
        self.status = 0
        self.cargo = self.root / "toolchain/bin/cargo"
        self.binaries = self.root / "toolchain/bin"
        self.hint = (3 << 32) | 16
        self.doc = {}
        for name, value in (
            ("ROOT", self.root),
            ("settings", lambda _: (self.manifest, self.source, False, [], self.doc)),
            ("stage_app", lambda *_: self.manifest),
            ("checkpoint", lambda *_: None),
            ("entry_hint", lambda _: self.hint),
        ):
            replacement = patch.object(build, name, value)
            replacement.start()
            self.addCleanup(replacement.stop)
        replacement = patch.object(build.subprocess, "Popen", side_effect=self.cargo_process)
        self.popen = replacement.start()
        self.addCleanup(replacement.stop)
        replacement = patch.object(build, "run", side_effect=self.strip)
        self.run = replacement.start()
        self.addCleanup(replacement.stop)
        replacement = patch.object(build, "compress_module", side_effect=lambda data: b"packed:" + data)
        self.compress = replacement.start()
        self.addCleanup(replacement.stop)
        replacement = patch.object(build, "compact_object", side_effect=self.compact)
        self.compactor = replacement.start()
        self.addCleanup(replacement.stop)

    def compact(self, source, target, binaries, env):
        target.write_bytes(b"compacted:" + source.read_bytes())

    def artifact(self, paths, *, name="paper", kind="bin", fresh=False):
        return {"reason": "compiler-artifact", "manifest_path": str(self.manifest),
                "target": {"name": name, "kind": [kind]},
                "filenames": list(map(str, paths)),
                "executable": str(paths[0]) if paths and kind == "bin" else None,
                "fresh": fresh}

    def cargo_process(self, *args, **kwargs):
        messages = [*self.artifacts, {"reason": "build-finished", "success": self.status == 0}]
        return SimpleNamespace(stdout=io.StringIO("".join(json.dumps(item) + "\n" for item in messages)),
                               wait=lambda: self.status)

    def strip(self, command, **kwargs):
        # Strip Cargo's authoritative combined object. Release's separate layout
        # step is mocked independently and must not rediscover dependencies.
        command = list(map(str, command))
        self.assertEqual(Path(command[0]).name, "rust-objcopy")
        self.assertIn("--strip-debug", command)
        removed = [arg.split("=", 1)[1] for arg in command if arg.startswith("--remove-section=")]
        self.assertEqual(removed, [".llvmbc", ".llvmcmd"],
                         "remove only compiler metadata; live function sections can contain .llvm hashes")
        self.assertTrue({"--strip-all", "--strip-unneeded", "-s"}.isdisjoint(command),
                        "the TRUEOS object loader requires the symbol table")
        self.assertEqual(Path(command[-2]), self.current)
        Path(command[-1]).write_bytes(b"stripped:" + self.current.read_bytes())

    def package(self, profile="dev", env=None):
        return build.build_app("paper", self.output, profile, self.cargo, self.binaries,
                               {} if env is None else env, {})

    def test_release_uses_shared_profile_and_cleans_only_its_child_environment(self):
        env = {"CARGO_PROFILE_RELEASE_LTO": "false",
               "CARGO_PROFILE_RELEASE_OPT_LEVEL": "0",
               "CARGO_PROFILE_RELEASE_STRIP": "symbols",
               "CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_OPT_LEVEL": "0",
               "CARGO_PROFILE_DEV_OPT_LEVEL": "0",
               "CARGO_ENCODED_RUSTFLAGS": "-C\x1fpanic=abort",
               "CARGO_BUILD_JOBS": "2"}
        original = env.copy()
        self.package("release", env)
        command = self.popen.call_args.args[0]
        self.assertIn("--release", command)
        configs = [command[index + 1] for index, arg in enumerate(command) if arg == "--config"]
        self.assertIn(str(self.root / "tools/release-profile.toml"), configs)
        child_env = self.popen.call_args.kwargs["env"]
        self.assertFalse(any(key.startswith("CARGO_PROFILE_RELEASE_") for key in child_env))
        self.assertEqual(child_env, {key: value for key, value in original.items()
                                    if not key.startswith("CARGO_PROFILE_RELEASE_")})
        self.assertEqual(env, original, "later host builds must retain their original release settings")
        self.assertIsNot(child_env, env)
        self.run.assert_called_once()
        self.compactor.assert_called_once()
        self.assertEqual(Path(self.compactor.call_args.args[0]).name, "module.debug-stripped.o")
        self.assertEqual(Path(self.compactor.call_args.args[1]).name, "module.stripped.o")

    def test_dev_does_not_apply_the_release_profile_or_change_its_environment(self):
        env = {"CARGO_PROFILE_RELEASE_LTO": "false", "CARGO_PROFILE_DEV_OPT_LEVEL": "0"}
        self.package(env=env)
        command = self.popen.call_args.args[0]
        self.assertNotIn("--release", command)
        self.assertNotIn(str(self.root / "tools/release-profile.toml"), command)
        self.assertEqual(self.popen.call_args.kwargs["env"], env)
        self.compactor.assert_not_called()

    def test_layout_changes_repackage_even_when_cargo_object_is_fresh(self):
        self.package("release")
        self.package("release")
        self.assertEqual(self.compactor.call_count, 1)
        script = self.root / "tools/rel-coalesce.ld"
        script.write_text(script.read_text() + "/* changed layout */\n")
        self.package("release")
        self.assertEqual(self.compactor.call_count, 2)

    def test_profile_switch_does_not_reuse_a_dev_package_for_release(self):
        package = self.package()
        original = package.read_bytes()
        self.package("release")
        self.compactor.assert_called_once()
        self.assertNotEqual(original, package.read_bytes())

    def test_packages_only_the_selected_cargo_binary_object(self):
        self.artifacts.insert(0, self.artifact([self.stale], kind="lib"))
        self.artifacts.insert(0, self.artifact([self.stale], name="another-app"))
        other_package = self.artifact([self.stale])
        other_package["manifest_path"] = str(self.root / "dependency/Cargo.toml")
        self.artifacts.insert(0, other_package)
        # Cargo's executable field is authoritative even when filenames also
        # names another object. Filesystem ordering must never select it.
        self.artifacts[-1]["filenames"].append(str(self.stale))
        package = self.package()
        self.assertEqual(package.read_bytes()[:4], b"TRBP")
        self.assertTrue(package.read_bytes().endswith(b"packed:stripped:" + self.current.read_bytes()))
        command = self.popen.call_args.args[0]
        self.assertEqual(command[1], "build")
        self.assertIn(str(self.root / "tools/trueos-object-native.json"), command)
        self.assertIn("-Zbuild-std=core,compiler_builtins,alloc", command)
        self.assertFalse(any(arg.startswith("-Zbuild-std=") and ",std" in arg for arg in command))
        self.assertNotIn("rustc", command)
        self.assertNotIn("-Zno-link", command)
        self.assertNotIn("--emit=obj", command)
        self.run.assert_called_once()

    def test_fresh_cargo_object_skips_repeated_stripping_and_packaging(self):
        package = self.package()
        previous = (package.read_bytes(), package.stat().st_mtime_ns)
        self.artifacts = [self.artifact([self.current], fresh=True)]
        self.assertEqual(self.package(), package)
        self.assertEqual(self.popen.call_count, 2, "Cargo must decide dependency freshness on every build")
        self.assertEqual(self.run.call_count, 1)
        self.assertEqual(self.compress.call_count, 1)
        self.assertEqual((package.read_bytes(), package.stat().st_mtime_ns), previous)

    def test_changed_cargo_object_repackages_even_when_the_path_is_unchanged(self):
        package = self.package()
        previous = package.read_bytes()
        self.current.write_bytes(b"updated Cargo object with changed code")
        self.package()
        self.assertEqual(self.run.call_count, 2)
        self.assertEqual(self.compress.call_count, 2)
        self.assertNotEqual(package.read_bytes(), previous)

    def test_unchanged_object_bytes_skip_packaging_after_its_mtime_changes(self):
        self.package()
        metadata = self.current.stat()
        os.utime(self.current, ns=(metadata.st_atime_ns, metadata.st_mtime_ns + 1_000_000_000))
        self.package()
        self.assertEqual(self.popen.call_count, 2)
        self.assertEqual(self.run.call_count, 1)
        self.assertEqual(self.compress.call_count, 1)

    def test_missing_selected_object_never_uses_a_stale_glob_match(self):
        self.artifacts = [self.artifact([self.current.with_name("paper-missing.o")])]
        with self.assertRaises(ValueError):
            self.package()
        self.run.assert_not_called()
        self.compress.assert_not_called()

    def test_missing_binary_artifact_never_uses_a_cached_object(self):
        self.artifacts = [self.artifact([self.stale], kind="lib")]
        with self.assertRaises(ValueError):
            self.package()
        self.run.assert_not_called()

    def test_conflicting_root_executable_artifacts_are_rejected(self):
        self.artifacts.append(self.artifact([self.stale]))
        with self.assertRaises(ValueError):
            self.package()
        self.run.assert_not_called()

    def test_nonobject_executable_is_rejected(self):
        executable = self.current.with_suffix("")
        executable.write_bytes(b"not a combined object")
        self.artifacts = [self.artifact([executable])]
        with self.assertRaises(ValueError):
            self.package()
        self.run.assert_not_called()

    def test_missing_executable_never_uses_a_filename_or_glob_match(self):
        self.artifacts[0]["executable"] = None
        with self.assertRaises(ValueError):
            self.package()
        self.run.assert_not_called()

    def test_corrupted_package_is_rebuilt_from_the_cargo_object(self):
        package = self.package()
        expected = package.read_bytes()
        package.write_bytes(b"damaged package")
        self.package()
        self.assertEqual(self.run.call_count, 2)
        self.assertEqual(self.compress.call_count, 2)
        self.assertEqual(package.read_bytes(), expected)

    def test_corrupted_stripped_object_is_rebuilt_from_the_cargo_object(self):
        self.package()
        stripped = Path(self.run.call_args.args[0][-1])
        stripped.write_bytes(b"damaged stripped object")
        self.package()
        self.assertEqual(self.run.call_count, 2)
        self.assertEqual(self.compress.call_count, 2)
        self.assertEqual(stripped.read_bytes(), b"stripped:" + self.current.read_bytes())

    def test_packaging_revision_change_repackages_a_fresh_cargo_object(self):
        package = self.package()
        expected = package.read_bytes()
        stamp = self.output / "objects/paper/inputs.json"
        previous = json.loads(stamp.read_text())
        previous["inputs"]["format"] = build.PACKAGE_REVISION - 1
        stamp.write_text(json.dumps(previous))
        self.artifacts = [self.artifact([self.current], fresh=True)]
        self.assertEqual(self.package(), package)
        self.assertEqual(self.run.call_count, 2)
        self.assertEqual(self.compress.call_count, 2)
        self.assertEqual(package.read_bytes(), expected)
        self.assertEqual(json.loads(stamp.read_text())["inputs"]["format"], build.PACKAGE_REVISION)
        self.package()
        self.assertEqual(self.run.call_count, 2)
        self.assertEqual(self.compress.call_count, 2)

    def test_legacy_or_malformed_stamp_is_replaced_then_fresh_builds_skip_packaging(self):
        package = self.package()
        expected = package.read_bytes()
        stamp = self.output / "objects/paper/inputs.json"
        self.artifacts = [self.artifact([self.current], fresh=True)]
        legacy = json.dumps([[str(self.current), 20, 123456]]) + json.dumps(0)
        for contents in (legacy, '{"inputs":', "[]"):
            with self.subTest(stamp=contents):
                stamp.write_text(contents)
                cargo_calls, strip_calls, compress_calls = (
                    self.popen.call_count, self.run.call_count, self.compress.call_count)
                self.assertEqual(self.package(), package)
                self.assertEqual(self.run.call_count, strip_calls + 1)
                self.assertEqual(self.compress.call_count, compress_calls + 1)
                self.assertEqual(package.read_bytes(), expected)
                self.assertIsInstance(json.loads(stamp.read_text()), dict)
                self.assertEqual(self.package(), package)
                self.assertEqual(self.popen.call_count, cargo_calls + 2)
                self.assertEqual(self.run.call_count, strip_calls + 1)
                self.assertEqual(self.compress.call_count, compress_calls + 1)

    def test_changed_package_flags_repackages_an_unchanged_cargo_object(self):
        package = self.package()
        previous = package.read_bytes()
        self.doc["package"] = {"metadata": {"trueos-blueprint": {"replicatable": True}}}
        self.package()
        self.assertEqual(self.run.call_count, 2)
        self.assertNotEqual(package.read_bytes(), previous)

    def test_remote_input_controller_role_requires_explicit_metadata(self):
        package = self.package()
        self.assertFalse(build.struct.unpack_from("<H", package.read_bytes(), 6)[0] & (1 << 12))
        self.doc["package"] = {"metadata": {"trueos-blueprint": {"remote-input-controller": True}}}
        self.package()
        self.assertTrue(build.struct.unpack_from("<H", package.read_bytes(), 6)[0] & (1 << 12))
        self.assertEqual(self.run.call_count, 2)

    def test_failed_cargo_does_not_package_a_preexisting_object(self):
        self.status = 1
        with self.assertRaises(ValueError):
            self.package()
        self.run.assert_not_called()
        self.compress.assert_not_called()


class DatabaseBundles(unittest.TestCase):
    def test_bundle_metadata_changes_rebuild_the_seed_without_changed_packages(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            kernel = root / "TRUEOS"
            tool = kernel / "tools/appdb-seed"
            tool.mkdir(parents=True)
            manifest = '[dependencies]\nredb={version="=4.4.0"}\n'
            (kernel / "Cargo.toml").write_text(manifest)
            (tool / "Cargo.toml").write_text(manifest)
            blueprints = root / "TRUEOS-Blueprints"
            blueprints.mkdir()
            bundles = blueprints / "appbundle.json"
            bundles.write_text('{"version":1,"bundles":{}}')
            output = root / "output"
            (output / "dist").mkdir(parents=True)
            (output / "dist/apps.bp").write_bytes(b"TRBP fixture")

            def seed(command, **kwargs):
                self.assertEqual(command[-1], bundles)
                (output / "app.db").write_bytes(bundles.read_bytes())

            with patch.object(build, "run", side_effect=seed) as run, patch.object(build, "lz4_frame", side_effect=lambda b: b):
                before = build.build_database(output, kernel, Path("/bin/cargo"), {}, ["apps"])
                self.assertEqual(build.build_database(output, kernel, Path("/bin/cargo"), {}, ["apps"]), before)
                self.assertEqual(run.call_count, 1)
                bundles.write_text('{"version":1,"bundles":{"codex.bp":{"requires":["sqlite.bp"]}}}')
                self.assertNotEqual(build.build_database(output, kernel, Path("/bin/cargo"), {}, ["apps"]), before)
                self.assertEqual(run.call_count, 2)


class SharedKernelSources(unittest.TestCase):
    def test_dependency_catalog_materializes_every_local_builtin_source(self):
        kernel = build.ROOT.parent / "TRUEOS"
        overlays = build.patches(kernel)
        packages = {package for package, _ in overlays}

        # The ordinary vendor tree is discovered automatically. The catalog
        # must also retain sources whose layouts or repositories need an
        # explicit identity, including nested workspaces and shared crates.
        for manifest in sorted((build.ROOT / "vendor").glob("*/Cargo.toml")):
            identity = build.package_identity(manifest)
            if identity is None:
                continue
            package, version = identity
            if package in build.KERNEL_PLATFORM_SOURCES:
                self.assertEqual(overlays[package, version], kernel / "vendor" / manifest.parent.name)
            else:
                self.assertEqual(overlays[package, version], manifest.parent)
        for package, version in (("infer", "0.22.0-trueos.1"), ("sunset", "0.5.0"),
                                 ("trueos-runtime", "0.1.0"), ("trueos-path", "0.1.0"),
                                 ("trueos-appbundle", "0.1.0"), ("trueos-ide", "0.1.0"),
                                 ("trueos-redb", "0.1.0"),
                                 ("winit", "0.31.0-beta.3")):
            self.assertIn((package, version), overlays)
        self.assertEqual(
            overlays[("infer", "0.22.0-trueos.1")],
            kernel.parent / "TRUEOS-V/vendor/infer",
        )
        for name in json.loads((build.ROOT / "buildins.json").read_text())["buildins"]:
            manifest, _, _, _, doc = build.settings(name)
            build.validate_dependency_alignment(name, manifest, doc, packages)

    def test_mutable_dependency_sources_are_staged_with_their_sibling_paths(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            crates = root / "stable/crates"
            for package in ("trueos-ide", "trueos-redb"):
                (crates / package / "src").mkdir(parents=True)
                (crates / package / "Cargo.toml").write_text(
                    f'[package]\nname="{package}"\nversion="0.1.0"\n'
                    + ('[dependencies]\ntrueos-redb={path="../trueos-redb"}\n'
                       if package == "trueos-ide" else ""))
                (crates / package / "src/lib.rs").write_text("stable")
            original = {
                ("trueos-ide", "0.1.0"): crates / "trueos-ide",
                ("trueos-redb", "0.1.0"): crates / "trueos-redb",
            }
            output = root / "output"
            staged = build.materialize_sources(output, original)
            for key, source in original.items():
                destination = staged[key]
                self.assertTrue(destination.is_relative_to(output / "source-overlays/blueprints/crates"))
                self.assertEqual((destination / "src/lib.rs").read_text(), "stable")
                self.assertTrue((destination.parent / source.name / "Cargo.toml").is_file())
            self.assertTrue((staged["trueos-ide", "0.1.0"].parent / "trueos-redb/Cargo.toml").is_file())

    def test_dependency_alignment_rejects_manifest_local_source_overrides(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            app = root / "example"
            (app / "src").mkdir(parents=True)
            manifest = app / "Cargo.toml"
            original_root, build.ROOT = build.ROOT, root
            self.addCleanup(setattr, build, "ROOT", original_root)
            build.validate_dependency_alignment(
                "example", manifest,
                {"dependencies": {"tokio": {"version": "=1.54.1"}}}, {"tokio"})
            with self.assertRaisesRegex(ValueError, "source override.*path"):
                build.validate_dependency_alignment(
                    "example", manifest,
                    {"dependencies": {"tokio": {"version": "=1.54.1", "path": "../tokio"}}},
                    {"tokio"})
            with self.assertRaisesRegex(ValueError, "source patches belong"):
                build.validate_dependency_alignment(
                    "example", manifest,
                    {"dependencies": {}, "patch": {"crates-io": {"tokio": {"path": "../tokio"}}}},
                    {"tokio"})

    def test_direct_kernel_vendor_dependency_is_fingerprinted(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            builtins = root / "TRUEOS-Buildins"
            app = builtins / "ssh"
            app.mkdir(parents=True)
            manifest = app / "Cargo.toml"
            manifest.write_text('[dependencies]\nsunset={path="../../TRUEOS/vendor/sunset"}\n')
            (builtins / "buildins.json").write_text('{"buildins":["ssh"]}')
            engine = root / "TRUEOS/vendor/sunset"
            engine.mkdir(parents=True)
            (engine / "Cargo.toml").write_text('[package]\nname="sunset"\nversion="0.5.0"\n')
            source = engine / "lib.rs"
            source.write_text("first")
            with patch.object(build, "ROOT", builtins), patch.object(build, "input_roots", return_value=[app]), patch.object(build, "patches", return_value={}):
                staged = root / "output/ssh/Cargo.toml"
                self.assertIn(str(engine), build.staged_manifest(staged, manifest).decode())
                self.assertEqual(build.external_dependency_roots(), [engine])
                before = build.source_digest(root / "TRUEOS")
                source.write_text("changed engine")
                self.assertNotEqual(before, build.source_digest(root / "TRUEOS"))

    def test_shared_v_vendor_dependency_keeps_its_owner(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            builtins = root / "TRUEOS-Buildins"
            manifest = builtins / "edit/crates/stdext/Cargo.toml"
            manifest.parent.mkdir(parents=True)
            manifest.write_text(
                '[dependencies]\n'
                'infer={path="../../../../TRUEOS-V/vendor/infer"}\n'
            )
            infer = root / "TRUEOS-V/vendor/infer"
            infer.mkdir(parents=True)
            (infer / "Cargo.toml").write_text(
                '[package]\nname="infer"\nversion="0.22.0-trueos.1"\n'
            )
            staged = root / "output/sources/edit/crates/stdext/Cargo.toml"
            with patch.object(build, "ROOT", builtins):
                text = build.staged_manifest(staged, manifest).decode()
            self.assertIn(str(infer), text)
            self.assertNotIn(str(root / "TRUEOS/vendor/infer"), text)

    def test_nested_staging_and_external_dependency_fingerprint(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            builtins = root / "TRUEOS-Buildins"
            app = builtins / "edit"
            manifest = app / "crates/edit/Cargo.toml"
            manifest.parent.mkdir(parents=True)
            manifest.write_text('[dependencies]\ninternal = { path = "../core" }\n'
                                'shared = { path = "../../../../TRUEOS-Blueprints/crates/ide" }\n')
            shared = root / "TRUEOS-Blueprints/crates/ide"
            shared.mkdir(parents=True)
            (shared / "Cargo.toml").write_text('[package]\nname="ide"\nversion="0.1.0"\n'
                                               '[dependencies]\nnested={path="../nested"}\n')
            (shared / "lib.rs").write_text("first")
            nested = shared.parent / "nested"
            nested.mkdir()
            (nested / "Cargo.toml").write_text('[package]\nname="nested"\nversion="0.1.0"\n')
            (nested / "lib.rs").write_text("nested")
            (builtins / "buildins.json").write_text('{"buildins":["edit"]}')
            staged = root / "output/sources/edit/crates/edit/Cargo.toml"
            with patch.object(build, "ROOT", builtins), patch.object(build, "input_roots", return_value=[app]), patch.object(build, "patches", return_value={}):
                text = build.staged_manifest(staged, manifest).decode()
                self.assertIn(str((staged.parent / "../core").resolve()), text)
                self.assertIn(str(shared), text)
                self.assertEqual(build.external_dependency_roots(), sorted([shared, nested]))
                before = build.source_digest(root / "TRUEOS")
                (nested / "lib.rs").write_text("changed")
                self.assertNotEqual(before, build.source_digest(root / "TRUEOS"))

    def test_kernel_platform_sources_cannot_be_shadowed_by_local_copies(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            kernel = root / "TRUEOS"
            builtins = root / "TRUEOS-Buildins"
            for package, name in build.KERNEL_PLATFORM_SOURCES.items():
                for repo in (kernel, builtins):
                    manifest = repo / "vendor" / name / "Cargo.toml"
                    manifest.parent.mkdir(parents=True)
                    version = name.removeprefix(package + "-")
                    manifest.write_text(f'[package]\nname="{package}"\nversion="{version}"\n')
            with patch.object(build, "ROOT", builtins):
                selected = build.patches(kernel)
                for package, name in build.KERNEL_PLATFORM_SOURCES.items():
                    version = name.removeprefix(package + "-")
                    self.assertEqual(selected[package, version], kernel / "vendor" / name)
                app = builtins / "app/Cargo.toml"
                for package, name in build.KERNEL_PLATFORM_SOURCES.items():
                    app.parent.mkdir(exist_ok=True)
                    app.write_text(f'[dependencies]\n{package} = {{path="../../vendor/{name}"}}\n')
                    staged = build.staged_manifest(root / "stage/Cargo.toml", app).decode()
                    self.assertIn(str(kernel / "vendor" / name), staged)
                (kernel / "vendor/mio-1.2.0/Cargo.toml").unlink()
                with self.assertRaisesRegex(ValueError, "missing shared kernel source for mio"):
                    build.patches(kernel)


if __name__ == "__main__":
    unittest.main()
