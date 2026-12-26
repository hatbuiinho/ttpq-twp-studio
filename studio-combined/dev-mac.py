#!/usr/bin/env python3
"""Build and run Studio from source on macOS, with an explicit in-app reload."""

import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time


PROJECT = Path(__file__).resolve().parent
WORKSPACE = PROJECT.parent
STUDIO_BINARY = "ttpq-studio-spike"
SOURCE_QUIET_SECONDS = 0.7
SCAN_INTERVAL = 0.25


def write_json(path, value):
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(value), encoding="utf-8")
    temporary.replace(path)


def source_stamp(project):
    files = [project / path for path in ("Cargo.toml", "Cargo.lock", "build.rs")]
    files.extend(path for path in (project / "src").rglob("*") if path.is_file())
    files.extend(path for path in (project / ".cargo").rglob("*") if path.is_file())
    results = []
    for path in sorted(files):
        try:
            metadata = path.stat()
            results.append((path.relative_to(project), metadata.st_mtime_ns, metadata.st_size))
        except FileNotFoundError:
            continue
    return tuple(results)


def configure():
    environment = os.environ.copy()
    tools = WORKSPACE / "toolchain"
    if (tools / "cargo/bin/cargo").is_file():
        environment.setdefault("CARGO_HOME", str(tools / "cargo"))
        environment.setdefault("RUSTUP_HOME", str(tools / "rustup"))
    cargo_bin = Path(environment.get("CARGO_HOME", Path.home() / ".cargo")) / "bin"
    environment["PATH"] = f"{cargo_bin}:{environment.get('PATH', os.defpath)}"
    cargo = shutil.which("cargo", path=environment["PATH"])
    if not cargo:
        raise RuntimeError("Không tìm được Cargo.")
    cache = WORKSPACE / "photo-embed-probe/target"
    target = Path(environment.get("CARGO_TARGET_DIR", cache))
    if not target.is_absolute():
        target = PROJECT / target
    environment["CARGO_TARGET_DIR"] = str(target)
    skill = Path.home() / "Documents/comic/.agents/skills/dan-trang-minh-hoa-ttpq-v11/SKILL.md"
    if skill.is_file():
        environment.setdefault("TTPQ_DEV_SKILL", str(skill))
    return environment, cargo, target / "debug" / STUDIO_BINARY


def copy_executable(source, destination):
    destination.parent.mkdir(parents=True)
    clone = subprocess.run(
        ["/bin/cp", "-c", str(source), str(destination)],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False,
    )
    if clone.returncode:
        shutil.copy2(source, destination)


def run_dev(project, session, command, executable, environment):
    log = session / "build.log"
    status = session / "status.json"
    reload_request = session / "reload.json"
    restore = session / "restore.json"
    version = 0
    active_version = 0
    available = None
    build = None
    app = None
    observed = source_stamp(project)
    attempted = None
    build_stamp = None
    updated_at = time.monotonic() - SOURCE_QUIET_SECONDS

    def launch(path, generation):
        app_env = {
            **environment,
            "TTPQ_DEV_SESSION": str(session),
            "TTPQ_DEV_GENERATION": str(generation),
        }
        print(f"TTPQ Studio dev #{generation} · Đang theo dõi mã nguồn.", flush=True)
        return subprocess.Popen([str(path)], cwd=project, env=app_env, start_new_session=True)

    try:
        while True:
            now = time.monotonic()
            stamp = source_stamp(project)
            if stamp != observed:
                observed, updated_at = stamp, now

            if build is not None and build.poll() is not None:
                result = build.returncode
                build = None
                if build_stamp == observed and result == 0:
                    next_version = version + 1
                    candidate = session / str(next_version) / "bin" / STUDIO_BINARY
                    try:
                        copy_executable(executable, candidate)
                    except OSError as error:
                        with log.open("a", encoding="utf-8") as output:
                            print(error, file=output)
                        shutil.rmtree(candidate.parent.parent, ignore_errors=True)
                        result = 1
                    else:
                        if available is not None and version != active_version:
                            shutil.rmtree(available.parent.parent)
                        available, version = candidate, next_version
                        write_json(status, {"phase": "ready", "generation": version})
                        if app is None:
                            app = launch(available, version)
                            active_version = version
                        else:
                            print("Bản mới đã sẵn sàng. Chọn Tải lại bản dev trong Studio.", flush=True)
                if build_stamp == observed and result != 0:
                    write_json(status, {"phase": "failed", "generation": version})
                    print(f"Biên dịch lỗi. Xem {log}", flush=True)
                    if app is None:
                        print("\n".join(log.read_text(errors="replace").splitlines()[-16:]), flush=True)

            if app is not None and app.poll() is not None:
                code = app.returncode
                if code != 0 or not reload_request.is_file():
                    return code
                request = json.loads(reload_request.read_text(encoding="utf-8"))
                if not (active_version < request["generation"] <= version):
                    return 1
                write_json(restore, request["session"])
                reload_request.unlink()
                last_version = active_version
                app = launch(available, version)
                active_version = version
                shutil.rmtree(session / str(last_version))

            if build is None and attempted != observed and now - updated_at >= SOURCE_QUIET_SECONDS:
                build_stamp = attempted = observed
                write_json(status, {"phase": "building", "generation": version})
                with log.open("w", encoding="utf-8") as output:
                    build = subprocess.Popen(
                        command, cwd=project, env=environment, start_new_session=True,
                        stdout=output, stderr=subprocess.STDOUT,
                    )
                print("Đang biên dịch bản dev…", flush=True)
            time.sleep(SCAN_INTERVAL)
    except KeyboardInterrupt:
        if app is not None and app.poll() is None:
            print("\nĐóng Studio sau khi lưu công việc để kết thúc phiên dev.", flush=True)
            signal.signal(signal.SIGINT, signal.SIG_IGN)
            app.wait()
        return 0
    finally:
        if build is not None and build.poll() is None:
            try:
                os.killpg(build.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            build.wait()


def main():
    if sys.platform != "darwin":
        raise RuntimeError("Chế độ dev theo dõi mã hiện hỗ trợ macOS.")
    environment, cargo, executable = configure()
    command = [cargo, "build", "--locked", "--offline", "--manifest-path", str(PROJECT / "Cargo.toml")]
    with tempfile.TemporaryDirectory(prefix="studio-dev-", dir=WORKSPACE) as name:
        return run_dev(PROJECT, Path(name), command, executable, environment)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError, ValueError) as error:
        print(f"TTPQ Studio dev: {error}", file=sys.stderr)
        sys.exit(1)
