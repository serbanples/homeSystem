import { describe, expect, it } from "vitest";
import {
  baseName,
  breadcrumbs,
  folderUrl,
  formatSize,
  joinPath,
  parentPath,
  parseFolderUrl,
  validateName,
} from "../../src/lib/paths";

describe("paths", () => {
  it("joins, splits and walks up", () => {
    expect(joinPath("/", "a")).toBe("/a");
    expect(joinPath("/a", "b c")).toBe("/a/b c");
    expect(parentPath("/a/b")).toBe("/a");
    expect(parentPath("/a")).toBe("/");
    expect(parentPath("/")).toBe("/");
    expect(baseName("/a/b.txt")).toBe("b.txt");
  });

  it("builds breadcrumbs", () => {
    expect(breadcrumbs("/", "My files")).toEqual([{ name: "My files", path: "/" }]);
    expect(breadcrumbs("/Photos/2026", "My files")).toEqual([
      { name: "My files", path: "/" },
      { name: "Photos", path: "/Photos" },
      { name: "2026", path: "/Photos/2026" },
    ]);
  });

  it("round-trips folder URLs with awkward names", () => {
    for (const path of ["/", "/Photos", "/a b/vacanță 🌊/#1?x=y%"]) {
      const url = folderUrl("home", path);
      expect(parseFolderUrl(url)).toEqual({ space: "home", path });
    }
    expect(folderUrl("shared", "/")).toBe("/drive/shared");
    expect(parseFolderUrl("/settings")).toBeNull();
    expect(parseFolderUrl("/drive/other/x")).toBeNull();
  });

  it("validates names like the server", () => {
    expect(validateName("report.pdf")).toBeNull();
    for (const bad of ["", "  ", ".", "..", "a/b", "a\\b", "tab\there", "x".repeat(256)]) {
      expect(validateName(bad), bad).not.toBeNull();
    }
  });

  it("formats sizes", () => {
    expect(formatSize(0)).toBe("0 B");
    expect(formatSize(1536)).toBe("1.5 KB");
    expect(formatSize(5 * 1024 * 1024)).toBe("5.0 MB");
    expect(formatSize(20 * 1024 ** 3)).toBe("20 GB");
  });
});
