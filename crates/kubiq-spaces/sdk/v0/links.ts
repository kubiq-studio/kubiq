// `links`: a web address in the browser that the user selects. `src/links.rs` checks the address.

import { send } from "./host";
import { str } from "./calls";

export const links = {
  open(url: string): void {
    send("openLink", { url: str(url, "url") });
  },
};
