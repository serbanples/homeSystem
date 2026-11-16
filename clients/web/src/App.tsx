import { useEffect, useState } from "react";
import type { User } from "@homesystem/api-client";
import { api, onSessionEnded } from "./api";
import { Drive } from "./pages/Drive";
import { Login } from "./pages/Login";
import { folderUrl, parseFolderUrl } from "./lib/paths";
import { navigate, usePathname } from "./lib/router";

export function App() {
  const [user, setUser] = useState<User | null>(api.currentUser());
  const pathname = usePathname();

  useEffect(() => onSessionEnded(() => setUser(null)), []);

  if (!user) {
    return <Login onLogin={setUser} />;
  }

  const location = parseFolderUrl(pathname);
  if (!location) {
    // Anything that isn't a drive URL goes to the home root.
    queueMicrotask(() => navigate(folderUrl("home", "/"), true));
    return null;
  }

  return (
    <div className="shell">
      <header className="topbar">
        <div className="brand">
          <img src="/favicon.svg" alt="" width={28} height={28} />
          <span>homeSystem</span>
        </div>
        <nav className="tabs" aria-label="Spaces">
          {(["home", "shared"] as const).map((space) => (
            <a
              key={space}
              href={folderUrl(space, "/")}
              aria-current={location.space === space ? "page" : undefined}
              onClick={(e) => {
                e.preventDefault();
                navigate(folderUrl(space, "/"));
              }}
            >
              {space === "home" ? "My files" : "Shared"}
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
      <main>
        <Drive key={`${location.space}:${location.path}`} space={location.space} path={location.path} user={user} />
      </main>
    </div>
  );
}
