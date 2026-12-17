// Servers on the loopback interface of this machine that the tests of the connections start (TCP and UDP, on a port the machine chooses).
import dgram from 'node:dgram';
import { once } from 'node:events';
import net from 'node:net';

/** Listens on 127.0.0.1 and returns the port. */
export async function listen(server: net.Server): Promise<number> {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return (server.address() as net.AddressInfo).port;
}

/** Binds on 127.0.0.1 and returns the port. */
export async function bind(socket: dgram.Socket): Promise<number> {
  socket.bind(0, '127.0.0.1');
  await once(socket, 'listening');
  return socket.address().port;
}

/** Closes a TCP server and waits for it to be down. */
export const close = (server: net.Server | dgram.Socket): Promise<void> => new Promise((resolve) => server.close(() => resolve()));

/** A server that reads a line and the end of the client's writing, and answers the line in capitals. */
export function capitalsServer(): net.Server {
  return net.createServer({ allowHalfOpen: true }, (socket) => {
    const parts: Buffer[] = [];
    socket.on('error', () => {});
    socket.on('data', (bytes: Buffer) => parts.push(bytes));
    socket.on('end', () => socket.end(Buffer.concat(parts).toString().toUpperCase()));
  });
}

/** A port of this machine that refuses connections: one a server had and gave back. */
export async function refusedPort(): Promise<number> {
  const gone = net.createServer();
  const port = await listen(gone);
  await close(gone);
  return port;
}
