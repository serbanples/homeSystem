import { useEffect, useState } from "react";
import type { User } from "@homesystem/api-client";
import { api, onSessionEnded } from "./api";
import { Devices } from "./pages/Devices";
import { Drive } from "./pages/Drive";
import { Links } from "./pages/Links";
import { Login } from "./pages/Login";
import { Pair } from "./pages/Pair";
import { PublicShare } from "./pages/PublicShare";
import { Trash } from "./pages/Trash";
import { folderUrl } from "./lib/paths";
import { navigate, usePathname } from "./lib/router";
import { DEVICES_URL, LINKS_URL, parseRoute, type Route } from "./lib/routes";

export function App() {
  const [user, setUser] = useState<User | null>(api.currentUser());
  const pathname = usePathname();
  const route = parseRoute(pathname);

  useEffect(() => onSessionEnded(() => setUser(null)), []);

  // Share links work without an account.
  if (route?.page === "share") {
    return <PublicShare token={route.token} path={route.path} />;
  }
  if (!user) {
    return <Login onLogin={setUser} />;
  }
  if (!route) {
    // Unknown URLs go to the home root.
    queueMicrotask(() => navigate(folderUrl("home", "/"), true));
    return null;
  }

  const tabs: { label: string; href: string; active: boolean }[] = [
    { label: "My files", href: folderUrl("home", "/"), active: isSpace(route, "home") },
    { label: "Shared", href: folderUrl("shared", "/"), active: isSpace(route, "shared") },
    ...(user.role === "child" ? [] : [{ label: "Links", href: LINKS_URL, active: route.page === "links" }]),
    { label: "Devices", href: DEVICES_URL, active: route.page === "devices" || route.page === "pair" },
  ];

  return (
    <div className="shell">
      <header className="topbar">
        <div className="brand">
          <img src="/favicon.svg" alt="" width={28} height={28} />
          <span>homeSystem</span>
        </div>
        <nav className="tabs" aria-label="Sections">
          {tabs.map((tab) => (
            <a
              key={tab.href}
              href={tab.href}
              aria-current={tab.active ? "page" : undefined}
              onClick={(e) => {
                e.preventDefault();
                navigate(tab.href);
              }}
            >
              {tab.label}
            </a>
          ))}
        </nav>
        <div className="user">
          <span className="muted">{user.displayName}</span>
          <button
            className="button small ghost"
            onClick={() => {
              void api.logout().finally(() => setUser(null));
            }}
          >
            Sign out
          </button>
        </div>
      </header>
      <main>{page(route, user, () => setUser(null))}</main>
    </div>
  );
}

function isSpace(route: Route, space: "home" | "shared"): boolean {
  return (route.page === "drive" || route.page === "trash") && route.space === space;
}

function page(route: Route, user: User, signedOut: () => void) {
  switch (route.page) {
    case "drive":
      return <Drive key={`${route.space}:${route.path}`} space={route.space} path={route.path} user={user} />;
    case "trash":
      return <Trash key={route.space} space={route.space} />;
    case "links":
      return <Links />;
    case "devices":
      return <Devices onSignedOut={signedOut} />;
    case "pair":
      return <Pair user={user} initialCode={new URLSearchParams(window.location.search).get("code") ?? ""} />;
    case "share":
      return null; // handled above
  }
}
