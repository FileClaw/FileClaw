#!/usr/bin/env python3
"""A minimal proxy for tools/proxy-check.sh: HTTP CONNECT or SOCKS 5, requiring a login.

Usage: test-proxy.py http|socks5 PORT USER PASSWORD
Only for local tests. It connects anywhere it is asked to.
"""

import asyncio
import base64
import sys

kind, port, user, password = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]


async def pipe(reader, writer):
    try:
        while data := await reader.read(65536):
            writer.write(data)
            await writer.drain()
    finally:
        writer.close()


async def tunnel(reader, writer, host, target_port):
    upstream_reader, upstream_writer = await asyncio.open_connection(host, target_port)
    await asyncio.gather(pipe(reader, upstream_writer), pipe(upstream_reader, writer))


async def http(reader, writer):
    header = await reader.readuntil(b"\r\n\r\n")
    lines = header.decode().split("\r\n")
    method, target, _ = lines[0].split(" ")
    expected = "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()
    authorized = any(line.lower() == f"proxy-authorization: {expected.lower()}" for line in lines[1:])
    if method != "CONNECT":
        writer.write(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n")
    elif not authorized:
        writer.write(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic\r\n\r\n")
    else:
        host, _, target_port = target.rpartition(":")
        writer.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
        await writer.drain()
        await tunnel(reader, writer, host.strip("[]"), int(target_port))
        return
    await writer.drain()
    writer.close()


async def socks5(reader, writer):
    version, count = await reader.readexactly(2)
    methods = await reader.readexactly(count)
    if version != 5 or 2 not in methods:
        writer.write(b"\x05\xff")
        writer.close()
        return
    writer.write(b"\x05\x02")
    _, length = await reader.readexactly(2)
    name = (await reader.readexactly(length)).decode()
    length = (await reader.readexactly(1))[0]
    secret = (await reader.readexactly(length)).decode()
    if (name, secret) != (user, password):
        writer.write(b"\x01\x01")
        writer.close()
        return
    writer.write(b"\x01\x00")
    _, command, _, address_type = await reader.readexactly(4)
    if address_type == 1:
        host = ".".join(str(byte) for byte in await reader.readexactly(4))
    elif address_type == 3:
        host = (await reader.readexactly((await reader.readexactly(1))[0])).decode()
    else:
        writer.write(b"\x05\x08\x00\x01\x00\x00\x00\x00\x00\x00")
        writer.close()
        return
    target_port = int.from_bytes(await reader.readexactly(2), "big")
    writer.write(b"\x05\x00\x00\x01\x7f\x00\x00\x01\x00\x00")
    await writer.drain()
    await tunnel(reader, writer, host, target_port)


async def serve(reader, writer):
    try:
        await (http if kind == "http" else socks5)(reader, writer)
    except (asyncio.IncompleteReadError, ConnectionError):
        writer.close()  # Port probes and dropped clients.


async def main():
    server = await asyncio.start_server(serve, "127.0.0.1", port)
    async with server:
        await server.serve_forever()


asyncio.run(main())
