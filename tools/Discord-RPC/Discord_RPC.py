#!/usr/bin/env python3
import argparse
import os
import signal
import subprocess
import sys
import time

try:
    from pypresence import Presence
except ImportError:
    sys.exit(0)

CLIENT_ID = "1579160572996616363"

parser = argparse.ArgumentParser(description="Discord Rich Presence for larp CNF")
parser.add_argument(
    "--profile",
    default="Series X Profile",
    help="Console profile displayed in Discord status",
)
parser.add_argument(
    "--title",
    default="Grand Theft Auto VI",
    help="Game title shown as the large image tooltip in Discord",
)
parser.add_argument(
    "--stop-file",
    default=None,
    help="Path to a sentinel file whose creation signals graceful shutdown",
)
parser.add_argument(
    "--parent-pid",
    type=int,
    default=None,
    help="Exit automatically if this PID terminates (Linux launcher; on Windows use --stop-file / --watch-process)",
)
parser.add_argument(
    "--watch-process",
    default=None,
    help="Exit automatically once this target process name starts and later exits",
)
args = parser.parse_args()

running = True
rpc = None
target_seen = False
WATCH_INTERVAL = 2.0  # seconds between process-list scans (tasklist is expensive)
_last_watch_check = 0.0
_last_watch_alive = False


def cleanup_rpc():
    global rpc
    if rpc is not None:
        try:
            rpc.clear()
        except Exception:
            pass
        try:
            rpc.close()
        except Exception:
            pass
        rpc = None


def handle_signal(signum, frame):
    global running
    running = False


def is_pid_alive(pid):
    if pid is None or pid <= 0:
        return True
    if os.name == "nt":
        import ctypes
        PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
        SYNCHRONIZE = 0x00100000
        handle = ctypes.windll.kernel32.OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, False, pid
        )
        if not handle:
            return False
        WAIT_TIMEOUT = 0x00000102
        res = ctypes.windll.kernel32.WaitForSingleObject(handle, 0)
        ctypes.windll.kernel32.CloseHandle(handle)
        return res == WAIT_TIMEOUT
    else:
        try:
            os.kill(pid, 0)
            return True
        except ProcessLookupError:
            return False
        except PermissionError:
            return True


def is_process_running(proc_name):
    target = proc_name.lower()
    if os.name == "nt":
        try:
            out = subprocess.check_output(
                ["tasklist", "/FI", f"IMAGENAME eq {proc_name}", "/NH"],
                stderr=subprocess.DEVNULL,
                text=True,
                creationflags=0x08000000,  # CREATE_NO_WINDOW
            )
            return target in out.lower()
        except Exception:
            return True
    else:
        my_pid = str(os.getpid())
        try:
            for entry in os.listdir("/proc"):
                if not entry.isdigit() or entry == my_pid:
                    continue
                try:
                    with open(f"/proc/{entry}/cmdline", "rb") as f:
                        raw_args = f.read().split(b"\x00")
                    for arg in raw_args:
                        if not arg or arg.startswith(b"-"):
                            continue
                        token = arg.decode("utf-8", "ignore").replace("\\", "/").lower()
                        if os.path.basename(token) == target:
                            return True
                except OSError:
                    continue
            return False
        except Exception:
            return True


def should_stop():
    global target_seen, _last_watch_check, _last_watch_alive
    if not running:
        return True
    if args.stop_file and os.path.exists(args.stop_file):
        return True
    if args.parent_pid and not is_pid_alive(args.parent_pid):
        return True
    if args.watch_process:
        now = time.monotonic()
        if now - _last_watch_check >= WATCH_INTERVAL:
            _last_watch_alive = is_process_running(args.watch_process)
            _last_watch_check = now
        alive = _last_watch_alive
        if alive:
            target_seen = True
        elif target_seen:
            return True
    return False


signal.signal(signal.SIGTERM, handle_signal)
signal.signal(signal.SIGINT, handle_signal)
if hasattr(signal, "SIGBREAK"):
    signal.signal(signal.SIGBREAK, handle_signal)

session_start = int(time.time())

try:
    while not should_stop():
        if rpc is None:
            try:
                client = Presence(CLIENT_ID)
                client.connect()
                rpc = client
            except Exception:
                rpc = None
                for _ in range(50):
                    if should_stop():
                        break
                    time.sleep(0.1)
                continue

        try:
            rpc.update(
                details="In-Game",
                state=args.profile,
                large_image="image",
                large_text=args.title,
                start=session_start,
            )
        except Exception:
            cleanup_rpc()
            for _ in range(30):
                if should_stop():
                    break
                time.sleep(0.1)
            continue

        # Poll every 0.25s for 15s so shutdown is near-instant
        for _ in range(60):
            if should_stop():
                break
            time.sleep(0.25)
finally:
    cleanup_rpc()
