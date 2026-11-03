"""Writes a file from a byte offset to stdout at a limited rate (bytes per second), for a resumed,
throttled upload through `ssh host 'cat >> file'`. Progress goes to stderr once a minute."""
import sys
import time

path, offset, rate = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
chunk = 32 * 1024
out = sys.stdout.buffer
with open(path, "rb") as f:
    f.seek(offset)
    start = time.monotonic()
    sent = 0
    last = start
    while True:
        data = f.read(chunk)
        if not data:
            break
        out.write(data)
        sent += len(data)
        # Keep the average at the limit: sleep until this many bytes were due.
        due = start + sent / rate
        now = time.monotonic()
        if due > now:
            time.sleep(due - now)
        if now - last >= 60:
            last = now
            sys.stderr.write(f"{time.strftime('%H:%M:%S')} {(offset + sent) / 1e6:.0f} MB, {sent / (now - start) / 1e3:.0f} KB/s\n")
            sys.stderr.flush()
out.flush()
sys.stderr.write(f"FERTIG {time.strftime('%H:%M:%S')} {(offset + sent) / 1e6:.0f} MB\n")
