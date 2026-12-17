#!/usr/bin/env python3
"""The sandbox's only way out: an HTTP CONNECT proxy on a unix socket that tunnels to a short list of hosts.

The sandbox runs in a network namespace with loopback alone. A socat inside it forwards 127.0.0.1:3128
to this socket, which runs outside. Usage: proxy.py SOCKET HOST_SUFFIX...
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


def allowed(host, suffixes):
    return any(host == s or host.endswith("." + s) for s in suffixes)


async def handle(reader, writer, suffixes):
    try:
        head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 20)
        method, target, _ = head.split(b"\r\n", 1)[0].decode().split(" ", 2)
        host, _, port = target.rpartition(":")
        if method != "CONNECT" or not allowed(host.lower(), suffixes):
            print(f"refused {method} {target}", flush=True)
            writer.write(b"HTTP/1.1 403 Forbidden\r\n\r\n")
            await writer.drain()
            return writer.close()
        up_r, up_w = await asyncio.wait_for(asyncio.open_connection(host, int(port)), 20)
        writer.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
        await writer.drain()
        await asyncio.gather(pipe(reader, up_w), pipe(up_r, writer))
    except Exception as e:  # a failed tunnel is the client's to retry
        print(f"error {type(e).__name__}: {e}", flush=True)
        writer.close()


async def main():
    sock, suffixes = sys.argv[1], [s.lower() for s in sys.argv[2:]]
    if os.path.exists(sock):
        os.unlink(sock)
    server = await asyncio.start_unix_server(lambda r, w: handle(r, w, suffixes), sock)
    os.chmod(sock, 0o600)
    print(f"proxy on {sock} for {suffixes}", flush=True)
    async with server:
        await server.serve_forever()


asyncio.run(main())
