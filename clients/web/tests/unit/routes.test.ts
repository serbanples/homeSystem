import { describe, expect, it } from "vitest";
import { parseRoute, shareUrl, trashUrl } from "../../src/lib/routes";

describe("routes", () => {
  it("parses every page", () => {
    expect(parseRoute("/drive/home/Photos")).toEqual({ page: "drive", space: "home", path: "/Photos" });
    expect(parseRoute("/trash/shared")).toEqual({ page: "trash", space: "shared" });
    expect(parseRoute("/links")).toEqual({ page: "links" });
    expect(parseRoute("/s/AbC-_1")).toEqual({ page: "share", token: "AbC-_1", path: "/" });
    expect(parseRoute("/s/tok/Day%201/x")).toEqual({ page: "share", token: "tok", path: "/Day 1/x" });
    expect(parseRoute("/trash/other")).toBeNull();
    expect(parseRoute("/nope")).toBeNull();
  });

  it("builds URLs that parse back", () => {
    expect(shareUrl("tok", "/Day 1/a#b")).toBe("/s/tok/Day%201/a%23b");
    expect(parseRoute(shareUrl("tok", "/Day 1/a#b"))).toEqual({ page: "share", token: "tok", path: "/Day 1/a#b" });
    expect(trashUrl("home")).toBe("/trash/home");
  });
});

import { restoredName } from "../../src/lib/paths";

describe("restoredName", () => {
  it("adds a suffix before the extension", () => {
    expect(restoredName("report.pdf")).toBe("report (restored).pdf");
    expect(restoredName("Photos")).toBe("Photos (restored)");
    expect(restoredName(".bashrc")).toBe(".bashrc (restored)");
  });
});

describe("account routes", () => {
  it("parses devices and pair", () => {
    expect(parseRoute("/devices")).toEqual({ page: "devices" });
    expect(parseRoute("/pair")).toEqual({ page: "pair" });
  });
});
