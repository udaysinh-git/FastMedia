"""Usage: door.py <port> <port of the server> <file>

Leads connections on the first port to the second one. While the file exists nobody listens there and
all connections are cut, as if the server was switched off.
"""

import os
import select
import socket
import sys
import threading
import time

port, server, closed = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
threading.stack_size(256 << 10)


def carry(one, other):
    with one, other:
        while not os.path.exists(closed):
            ready, _, _ = select.select([one, other], [], [], 0.2)
            for side in ready:
                try:
                    data = side.recv(65536)
                    if not data:
                        return
                    (other if side is one else one).sendall(data)
                except OSError:
                    return


while True:
    if os.path.exists(closed):
        time.sleep(0.1)
        continue
    with socket.create_server(("127.0.0.1", port)) as door:
        door.settimeout(0.2)
        while not os.path.exists(closed):
            try:
                guest, _ = door.accept()
            except TimeoutError:
                continue
            host = socket.create_connection(("127.0.0.1", server))
            threading.Thread(target=carry, args=(guest, host), daemon=True).start()
