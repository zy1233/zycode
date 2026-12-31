// The backend of the app: the Rust of `ext/zycode-mobile-nshm`.
import { Clipboard } from "nsh";
import { Phone, Session } from "zycode-mobile-nshm";
import type { Backend, Watch } from "./backend";
import type { Change, Listed } from "./types";

export const device: Backend = {
  computers: async () => JSON.parse(await Phone.computers()) as string[],
  computerOf: (link) => Phone.computerOf(link),
  pair: (link) => Phone.pair(link),
  forget: async (computer) => {
    await Phone.forget(computer);
  },
  sessions: async (computer) => JSON.parse(await Phone.sessions(computer)) as Listed[],
  start: (computer, cwd) => Phone.start(computer, cwd),
  scan: () => Phone.scan(),
  paste: () => Clipboard.readText(),
  watch: (computer, session) => watch(new Session(computer, session)),
  rehearse: () => watch(new Session(null, null)),
  memory: () => Phone.memory(),
};

function watch(session: Session): Watch {
  return {
    next: async () => {
      const change = await session.next();
      return change === null ? null : (JSON.parse(change) as Change);
    },
    wake: () => session.wake(),
    send: (text) => session.send(text),
    stop: () => session.stop(),
    answer: (request, option, title) => session.answer(request, option, title),
    close: () => session.dispose(),
  };
}
