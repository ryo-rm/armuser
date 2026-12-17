// A worker that runs guest threads of a session (Session.attachWorkers): the entry of the package answers the attach messages of its own port, and
// answerAttach those of a MessagePort that the page hands it, whose other end the page gave the worker that steps.
import { answerAttach } from '@armuser/linux/worker';

self.addEventListener('message', (event) => {
  if (event.data?.port) answerAttach(event.data.port);
});
