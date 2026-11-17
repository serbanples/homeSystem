import { useCallback, useEffect, useRef, useState, type DragEvent } from "react";
import type { Entry, Space, User } from "@homesystem/api-client";
import { api, errorMessage, RESUMABLE_THRESHOLD, resumeStore } from "../api";
import { ConfirmDialog, PromptDialog } from "../components/Dialog";
import { ShareDialog } from "../components/ShareDialog";
import { hasThumbnail, iconFor, Thumb } from "../components/Thumb";
import {
  breadcrumbs,
  folderUrl,
  formatDate,
  formatSize,
  joinPath,
  parentPath,
  validateName,
} from "../lib/paths";
import { navigate } from "../lib/router";
import { trashUrl } from "../lib/routes";

interface Upload {
  id: number;
  name: string;
  state: "uploading" | "done" | "failed";
  /** 0–100 for resumable uploads. */
  percent?: number;
  error?: string;
}

type DialogState =
  | { kind: "new-folder" }
  | { kind: "rename"; entry: Entry }
  | { kind: "delete"; entry: Entry }
  | { kind: "share"; entry: Entry }
  | null;

let uploadIds = 0;

export function Drive({ space, path, user }: { space: Space; path: string; user: User }) {
  const [entries, setEntries] = useState<Entry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [uploads, setUploads] = useState<Upload[]>([]);
  const [dialog, setDialog] = useState<DialogState>(null);
  const [dragging, setDragging] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const readOnly = space === "shared" && user.role === "child";
  const canShare = user.role !== "child";

  const load = useCallback(async () => {
    setError(null);
    try {
      const all: Entry[] = [];
      let cursor: string | undefined;
      do {
        const page = await api.unwrap(
          api.client.GET("/drive/{space}/entries", {
            params: { path: { space }, query: { path, cursor, limit: 500 } },
          }),
        );
        all.push(...page.items);
        cursor = page.nextCursor;
      } while (cursor);
      setEntries(all);
    } catch (err) {
      setEntries([]);
      setError(errorMessage(err));
    }
  }, [space, path]);

  useEffect(() => {
    setEntries(null);
    void load();
  }, [load]);

  async function uploadFiles(files: FileList | File[]) {
    const list = Array.from(files);
    if (list.length === 0) return;
    const items = list.map((f) => ({ id: ++uploadIds, name: f.name, state: "uploading" as const }));
    setUploads((u) => [...items, ...u]);
    await Promise.all(
      list.map(async (file, i) => {
        const id = items[i]!.id;
        try {
          const dest = joinPath(path, file.name);
          if (file.size >= RESUMABLE_THRESHOLD) {
            await api.uploadResumable(space, dest, file, {
              resume: resumeStore,
              onProgress: (sent, total) => {
                const percent = total ? Math.floor((sent / total) * 100) : 100;
                setUploads((u) => u.map((x) => (x.id === id ? { ...x, percent } : x)));
              },
            });
          } else {
            await api.upload(space, dest, file);
          }
          setUploads((u) => u.map((x) => (x.id === id ? { ...x, state: "done" } : x)));
        } catch (err) {
          setUploads((u) =>
            u.map((x) => (x.id === id ? { ...x, state: "failed", error: errorMessage(err) } : x)),
          );
        }
      }),
    );
    void load();
  }

  async function download(entry: Entry) {
    try {
      const response = await api.download(space, entry.path);
      const url = URL.createObjectURL(await response.blob());
      const a = document.createElement("a");
      a.href = url;
      a.download = entry.name;
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    } catch (err) {
      setError(errorMessage(err));
    }
  }

  function onDrop(e: DragEvent) {
    e.preventDefault();
    setDragging(false);
    if (!readOnly && e.dataTransfer.files.length) void uploadFiles(e.dataTransfer.files);
  }

  function rowActions(entry: Entry) {
    return (
      <>
        {entry.kind === "file" && (
          <button className="button small ghost" onClick={() => void download(entry)}>
            Download
          </button>
        )}
        {canShare && (
          <button className="button small ghost" onClick={() => setDialog({ kind: "share", entry })}>
            Share
          </button>
        )}
        {!readOnly && (
          <>
            <button className="button small ghost" onClick={() => setDialog({ kind: "rename", entry })}>
              Rename
            </button>
            <button
              className="button small ghost danger-text"
              onClick={() => setDialog({ kind: "delete", entry })}
            >
              Delete
            </button>
          </>
        )}
      </>
    );
  }

  const rootName = space === "home" ? "My files" : "Shared";

  return (
    <section
      className={`drive ${dragging ? "dragging" : ""}`}
      onDragOver={(e) => {
        if (readOnly) return;
        e.preventDefault();
        setDragging(true);
      }}
      onDragLeave={(e) => {
        if (e.currentTarget === e.target) setDragging(false);
      }}
      onDrop={onDrop}
    >
      <div className="toolbar">
        <nav className="crumbs" aria-label="Folder path">
          {breadcrumbs(path, rootName).map((c, i, all) => (
            <span key={c.path}>
              {i > 0 && <span className="sep">/</span>}
              {i === all.length - 1 ? (
                <strong>{c.name}</strong>
              ) : (
                <a
                  href={folderUrl(space, c.path)}
                  onClick={(e) => {
                    e.preventDefault();
                    navigate(folderUrl(space, c.path));
                  }}
                >
                  {c.name}
                </a>
              )}
            </span>
          ))}
        </nav>
        {!readOnly && (
          <div className="actions">
            <a
              className="button ghost"
              href={trashUrl(space)}
              onClick={(e) => {
                e.preventDefault();
                navigate(trashUrl(space));
              }}
            >
              Trash
            </a>
            <button className="button ghost" onClick={() => setDialog({ kind: "new-folder" })}>
              New folder
            </button>
            <button className="button primary" onClick={() => fileInput.current?.click()}>
              Upload
            </button>
            <input
              ref={fileInput}
              type="file"
              multiple
              hidden
              data-testid="file-input"
              onChange={(e) => {
                if (e.target.files) void uploadFiles(e.target.files);
                e.target.value = "";
              }}
            />
          </div>
        )}
      </div>

      {error && (
        <p className="error banner" role="alert">
          {error}
        </p>
      )}

      {uploads.length > 0 && (
        <ul className="uploads" aria-label="Uploads">
          {uploads.slice(0, 5).map((u) => (
            <li key={u.id} className={u.state}>
              <span className="name">{u.name}</span>
              <span>
                {u.state === "failed"
                  ? u.error
                  : u.state === "done"
                    ? "Uploaded"
                    : u.percent !== undefined
                      ? `Uploading… ${u.percent}%`
                      : "Uploading…"}
              </span>
            </li>
          ))}
        </ul>
      )}

      {entries === null ? (
        <p className="muted pad">Loading…</p>
      ) : entries.length === 0 && !error ? (
        <div className="empty">
          <p>This folder is empty.</p>
          {!readOnly && <p className="muted">Drop files here or use Upload.</p>}
        </div>
      ) : (
        <table className="entries">
          <thead>
            <tr>
              <th>Name</th>
              <th className="num">Size</th>
              <th className="hide-sm">Modified</th>
              <th className="hide-sm" aria-label="Actions" />
            </tr>
          </thead>
          <tbody>
            {path !== "/" && (
              <tr>
                <td colSpan={4}>
                  <a
                    href={folderUrl(space, parentPath(path))}
                    onClick={(e) => {
                      e.preventDefault();
                      navigate(folderUrl(space, parentPath(path)));
                    }}
                  >
                    ↩ Up
                  </a>
                </td>
              </tr>
            )}
            {entries.map((entry) => (
              <tr key={entry.path}>
                <td>
                  <div className="name-cell">
                    {entry.kind === "file" && hasThumbnail(entry.mimeType) ? (
                      <Thumb icon={iconFor(entry.mimeType)} load={() => api.thumbnail(space, entry.path)} />
                    ) : (
                      <span className="icon" aria-hidden>
                        {iconFor(entry.mimeType, entry.kind === "folder")}
                      </span>
                    )}
                    {entry.kind === "folder" ? (
                      <a
                        href={folderUrl(space, entry.path)}
                        onClick={(e) => {
                          e.preventDefault();
                          navigate(folderUrl(space, entry.path));
                        }}
                      >
                        {entry.name}
                      </a>
                    ) : (
                      <button className="link" onClick={() => void download(entry)}>
                        {entry.name}
                      </button>
                    )}
                  </div>
                  {/* Small screens: actions go on their own line under the name. */}
                  <div className="row-actions stacked">{rowActions(entry)}</div>
                </td>
                <td className="num muted">{entry.kind === "file" ? formatSize(entry.size) : "—"}</td>
                <td className="muted hide-sm">{formatDate(entry.modifiedAt)}</td>
                <td className="row-actions hide-sm">{rowActions(entry)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}

      {dialog?.kind === "new-folder" && (
        <PromptDialog
          title="New folder"
          label="Folder name"
          confirmLabel="Create"
          validate={validateName}
          onClose={() => setDialog(null)}
          onSubmit={async (name) => {
            await api.unwrap(
              api.client.POST("/drive/{space}/folders", {
                params: { path: { space } },
                body: { path: joinPath(path, name) },
              }),
            );
            await load();
          }}
        />
      )}
      {dialog?.kind === "rename" && (
        <PromptDialog
          title={`Rename ${dialog.entry.kind}`}
          label="New name"
          initial={dialog.entry.name}
          confirmLabel="Rename"
          validate={validateName}
          onClose={() => setDialog(null)}
          onSubmit={async (name) => {
            if (name === dialog.entry.name) return;
            await api.unwrap(
              api.client.POST("/drive/{space}/move", {
                params: { path: { space } },
                body: { from: dialog.entry.path, to: joinPath(path, name), overwrite: false },
              }),
            );
            await load();
          }}
        />
      )}
      {dialog?.kind === "delete" && (
        <ConfirmDialog
          title={`Delete ${dialog.entry.name}?`}
          message={
            dialog.entry.kind === "folder"
              ? "The folder and everything in it will move to the trash. You can restore it from there for 30 days."
              : "The file will move to the trash. You can restore it from there for 30 days."
          }
          confirmLabel="Move to trash"
          danger
          onClose={() => setDialog(null)}
          onConfirm={async () => {
            await api.unwrap(
              api.client.DELETE("/drive/{space}/entry", {
                params: { path: { space }, query: { path: dialog.entry.path } },
              }),
            );
            await load();
          }}
        />
      )}
      {dialog?.kind === "share" && (
        <ShareDialog space={space} entry={dialog.entry} onClose={() => setDialog(null)} />
      )}
      {dragging && <div className="drop-hint">Drop to upload to {breadcrumbs(path, rootName).at(-1)?.name}</div>}
    </section>
  );
}
