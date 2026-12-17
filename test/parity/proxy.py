#!/usr/bin/env python3
"""The sandbox's only way out: one unix socket per allowed host, each a plain TCP tunnel to that host's port 443.

The sandbox runs in a network namespace with loopback alone. Its /etc/hosts maps each allowed host to
a loopback address, and a socat on that address's port 443 forwards to the host's socket here, which
runs outside. A name that is not on the list does not resolve. Usage: proxy.py SOCKDIR HOST...
"""
import asyncio
import os
import sys


async def pipe(r, w):
    try:
        while data := await r.read(65536):
            w.write(data)
            await w.drain()
    except (ConnectionError, asyncio.CancelledError):
        pass
    finally:
        w.close()


def tunnel(host):
    async def handle(reader, writer):
        try:
            up_r, up_w = await asyncio.wait_for(asyncio.open_connection(host, 443), 20)
        except Exception as e:  # the client retries a failed tunnel
            print(f"{host}: {type(e).__name__}: {e}", flush=True)
            return writer.close()
        await asyncio.gather(pipe(reader, up_w), pipe(up_r, writer))
    return handle


async def main():
    sockdir, hosts = sys.argv[1], sys.argv[2:]
    servers = []
    for host in hosts:
        path = os.path.join(sockdir, host + ".sock")
        if os.path.exists(path):
            os.unlink(path)
        servers.append(await asyncio.start_unix_server(tunnel(host), path))
        os.chmod(path, 0o600)
    print(f"tunnels for {hosts}", flush=True)
    await asyncio.gather(*(s.serve_forever() for s in servers))


asyncio.run(main())
