"""Sent over stdin to the dedicated client pod. No credentials or retries."""
from concurrent.futures import ThreadPoolExecutor
import errno
from http.client import HTTPConnection
import json
import sys


def request(address):
    connection = HTTPConnection(address, timeout=2)
    try:
        try:
            connection.connect()
        except OSError as exc:
            # A rejected or dropped connection is an outage. Protocol errors,
            # a wrong payload or a broken client must not count as one.
            if isinstance(exc, TimeoutError) or exc.errno in {
                errno.ECONNREFUSED, errno.EHOSTUNREACH, errno.ENETUNREACH
            }:
                return None
            raise
        connection.request("GET", "/")
        response = connection.getresponse()
        if response.status != 200:
            raise RuntimeError("Unexpected HTTP response")
        return response.read(256).decode("ascii")
    finally:
        connection.close()


def sample(target, control):
    concurrency = 12
    addresses = [target] * 120
    before = request(control)
    with ThreadPoolExecutor(max_workers=concurrency) as pool:
        replies = list(pool.map(request, addresses))
    after = request(control)
    return {
        "attempts": len(replies),
        "successes": sum(reply is not None for reply in replies),
        "responders": sorted(set(replies) - {None}),
        "control": [before, after],
        "concurrency": concurrency,
    }


if __name__ == "__main__":
    print(json.dumps(sample(*sys.argv[1:])))
