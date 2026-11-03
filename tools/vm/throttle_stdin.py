"""Passes stdin to stdout at a limited rate (bytes per second), for a throttled upload of a stream
(`tar cf - … | python throttle_stdin.py 200000 | ssh host 'cat > file'`): the PC's upstream is
about 1 MB/s, and a full upload lets the game clients lag. Progress to stderr once a minute."""
import sys
import time

rate = int(sys.argv[1])
chunk = 32 * 1024
src, out = sys.stdin.buffer, sys.stdout.buffer
start = time.monotonic()
sent = 0
last = start
while True:
    data = src.read(chunk)
    if not data:
        break
    out.write(data)
    sent += len(data)
    due = start + sent / rate
    now = time.monotonic()
    if due > now:
        time.sleep(due - now)
    if now - last >= 60:
        last = now
        sys.stderr.write(f"{time.strftime('%H:%M:%S')} {sent / 1e6:.0f} MB, {sent / (now - start) / 1e3:.0f} KB/s\n")
        sys.stderr.flush()
out.flush()
sys.stderr.write(f"FERTIG {time.strftime('%H:%M:%S')} {sent / 1e6:.0f} MB\n")
