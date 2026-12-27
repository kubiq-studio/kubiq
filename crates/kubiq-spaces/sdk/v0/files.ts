// `fs` since 0.5: the files that the user selects, and files as bytes.

import { host } from "./host";
import { call, str } from "./calls";
import { fs as text } from "./index";

export const fs = {
  ...text,
  pick: (options: any = {}): Promise<any[]> =>
    call("fs.pick", { kind: options.kind, title: options.title, extensions: options.extensions, name: options.name }),
  readBytes: (path: string): Promise<Uint8Array> =>
    call("fs.readBytes", { path: str(path, "path") }).then((data) => host.fromBase64(data)),
  writeBytes: (path: string, bytes: Uint8Array): Promise<void> => {
    const to = str(path, "path");
    if (!(bytes instanceof Uint8Array)) throw new TypeError("bytes must be a Uint8Array.");
    const base64 = host.toBase64(bytes);
    if (base64 == null) return Promise.reject(Object.assign(new Error("fs: the bytes are larger than 16 MiB."), { code: "too-large" }));
    return call("fs.writeBytes", { path: to, base64 }).then(() => undefined);
  },
};
