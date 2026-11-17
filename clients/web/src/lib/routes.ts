/** The app's pages and their URLs. */
import { folderUrl, parseFolderUrl } from "./paths";

export type SpaceName = "home" | "shared";

export type Route =
  | { page: "drive"; space: SpaceName; path: string }
  | { page: "trash"; space: SpaceName }
  | { page: "links" }
  | { page: "devices" }
  | { page: "pair" }
  | { page: "share"; token: string; path: string };

function decodeSegments(rest: string): string[] {
  return rest
    .split("/")
    .filter(Boolean)
    .map((s) => {
      try {
        return decodeURIComponent(s);
      } catch {
        return s;
      }
    });
}

function encodeSegments(path: string): string {
  return path.split("/").filter(Boolean).map(encodeURIComponent).join("/");
}

/** `/s/<token>` or `/s/<token>/<folder inside the share>`. */
export function shareUrl(token: string, path = "/"): string {
  const rest = encodeSegments(path);
  return `/s/${encodeURIComponent(token)}${rest ? `/${rest}` : ""}`;
}

export function trashUrl(space: SpaceName): string {
  return `/trash/${space}`;
}

export const LINKS_URL = "/links";
export const DEVICES_URL = "/devices";
/** Where pairing codes are approved (the server returns this as `verificationPath`). */
export const PAIR_URL = "/pair";

export function parseRoute(pathname: string): Route | null {
  const drive = parseFolderUrl(pathname);
  if (drive) return { page: "drive", ...drive };
  const trash = /^\/trash\/(home|shared)\/?$/.exec(pathname);
  if (trash) return { page: "trash", space: trash[1] as SpaceName };
  if (/^\/links\/?$/.test(pathname)) return { page: "links" };
  if (/^\/devices\/?$/.test(pathname)) return { page: "devices" };
  if (/^\/pair\/?$/.test(pathname)) return { page: "pair" };
  const share = /^\/s\/([A-Za-z0-9_-]+)(\/.*)?$/.exec(pathname);
  if (share) {
    return { page: "share", token: share[1]!, path: `/${decodeSegments(share[2] ?? "").join("/")}` };
  }
  return null;
}

export { folderUrl };
