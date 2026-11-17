/** Helpers for drive paths (`/` or `/a/b`) and display formatting. */

export function joinPath(folder: string, name: string): string {
  return folder === "/" ? `/${name}` : `${folder}/${name}`;
}

export function parentPath(path: string): string {
  const i = path.lastIndexOf("/");
  return i <= 0 ? "/" : path.slice(0, i);
}

export function baseName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

export interface Crumb {
  name: string;
  path: string;
}

/** `/a/b` → [{root}, {a, /a}, {b, /a/b}]. */
export function breadcrumbs(path: string, rootName: string): Crumb[] {
  const crumbs: Crumb[] = [{ name: rootName, path: "/" }];
  let current = "";
  for (const part of path.split("/").filter(Boolean)) {
    current += `/${part}`;
    crumbs.push({ name: part, path: current });
  }
  return crumbs;
}

/** A name the server will accept for a single path component. */
export function validateName(name: string): string | null {
  const trimmed = name.trim();
  if (!trimmed) return "Name can't be empty";
  if (trimmed === "." || trimmed === "..") return "That name is reserved";
  if (/[/\\]/.test(trimmed)) return "Names can't contain / or \\";
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f]/.test(trimmed)) return "Names can't contain control characters";
  if (new TextEncoder().encode(trimmed).length > 255) return "Name is too long";
  return null;
}

const UNITS = ["B", "KB", "MB", "GB", "TB"];

export function formatSize(bytes: number): string {
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = unit === 0 || value >= 10 ? 0 : 1;
  return `${value.toFixed(digits)} ${UNITS[unit]}`;
}

export function formatDate(iso: string, now: Date = new Date()): string {
  const date = new Date(iso);
  const sameDay = date.toDateString() === now.toDateString();
  return sameDay
    ? date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })
    : date.toLocaleDateString(undefined, {
        year: date.getFullYear() === now.getFullYear() ? undefined : "numeric",
        month: "short",
        day: "numeric",
      });
}

/** URL for a folder in the app: `/drive/home/Photos/2026` (segments encoded). */
export function folderUrl(space: string, path: string): string {
  const encoded = path
    .split("/")
    .filter(Boolean)
    .map(encodeURIComponent)
    .join("/");
  return `/drive/${space}${encoded ? `/${encoded}` : ""}`;
}

/** Inverse of {@link folderUrl}; `null` if the URL isn't a drive URL. */
export function parseFolderUrl(pathname: string): { space: "home" | "shared"; path: string } | null {
  const match = /^\/drive\/(home|shared)(\/.*)?$/.exec(pathname);
  if (!match) return null;
  const rest = (match[2] ?? "")
    .split("/")
    .filter(Boolean)
    .map((s) => {
      try {
        return decodeURIComponent(s);
      } catch {
        return s;
      }
    });
  return { space: match[1] as "home" | "shared", path: `/${rest.join("/")}` };
}

/** `report.pdf` → `report (restored).pdf`. */
export function restoredName(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? `${name.slice(0, dot)} (restored)${name.slice(dot)}` : `${name} (restored)`;
}
