import { useCallback, useEffect, useState } from "react";
import { ApiError, type TrashItem } from "@homesystem/api-client";
import { api, errorMessage } from "../api";
import { ConfirmDialog, PromptDialog } from "../components/Dialog";
import { iconFor } from "../components/Thumb";
import {
  baseName,
  folderUrl,
  formatDate,
  formatSize,
  joinPath,
  parentPath,
  restoredName,
  validateName,
} from "../lib/paths";
import { navigate } from "../lib/router";
import type { SpaceName } from "../lib/routes";

type DialogState =
  | { kind: "rename-restore"; item: TrashItem }
  | { kind: "purge"; item: TrashItem }
  | { kind: "empty" }
  | null;

export function Trash({ space }: { space: SpaceName }) {
  const [items, setItems] = useState<TrashItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [dialog, setDialog] = useState<DialogState>(null);

  const load = useCallback(async () => {
    setError(null);
    try {
      const all: TrashItem[] = [];
      let cursor: string | undefined;
      do {
        const page = await api.unwrap(
          api.client.GET("/drive/{space}/trash", { params: { path: { space }, query: { cursor, limit: 500 } } }),
        );
        all.push(...page.items);
        cursor = page.nextCursor;
      } while (cursor);
      setItems(all);
    } catch (err) {
      setItems([]);
      setError(errorMessage(err));
    }
  }, [space]);

  useEffect(() => {
    void load();
  }, [load]);

  async function restore(item: TrashItem, path?: string) {
    const entry = await api.unwrap(
      api.client.POST("/drive/{space}/trash/{id}/restore", {
        params: { path: { space, id: item.id } },
        body: path ? { path } : {},
      }),
    );
    setNotice(`Restored ${entry.name} to ${parentPath(entry.path)}`);
    await load();
  }

  async function tryRestore(item: TrashItem) {
    setError(null);
    try {
      await restore(item);
    } catch (err) {
      if (err instanceof ApiError && err.code === "conflict") {
        setDialog({ kind: "rename-restore", item });
      } else {
        setError(errorMessage(err));
      }
    }
  }

  const back = folderUrl(space, "/");
  return (
    <section className="drive">
      <div className="toolbar">
        <nav className="crumbs" aria-label="Folder path">
          <a
            href={back}
            onClick={(e) => {
              e.preventDefault();
              navigate(back);
            }}
          >
            {space === "home" ? "My files" : "Shared"}
          </a>
          <span className="sep">/</span>
          <strong>Trash</strong>
        </nav>
        {items && items.length > 0 && (
          <div className="actions">
            <button className="button ghost danger-text" onClick={() => setDialog({ kind: "empty" })}>
              Empty trash
            </button>
          </div>
        )}
      </div>
      {error && (
        <p className="error banner" role="alert">
          {error}
        </p>
      )}
      {notice && (
        <p className="notice banner" role="status">
          {notice}
        </p>
      )}
      {items === null ? (
        <p className="muted pad">Loading…</p>
      ) : items.length === 0 && !error ? (
        <div className="empty">
          <p>The trash is empty.</p>
          <p className="muted">Deleted files stay here for 30 days.</p>
        </div>
      ) : (
        <table className="entries">
          <thead>
            <tr>
              <th>Name</th>
              <th className="num">Size</th>
              <th className="hide-sm">Deleted</th>
              <th className="hide-sm" aria-label="Actions" />
            </tr>
          </thead>
          <tbody>
            {items.map((item) => {
              const actions = (
                <>
                  <button className="button small ghost" onClick={() => void tryRestore(item)}>
                    Restore
                  </button>
                  <button className="button small ghost danger-text" onClick={() => setDialog({ kind: "purge", item })}>
                    Delete forever
                  </button>
                </>
              );
              return (
                <tr key={item.id}>
                  <td>
                    <div className="name-cell">
                      <span className="icon" aria-hidden>
                        {iconFor(undefined, item.kind === "folder")}
                      </span>
                      <span>
                        {item.name}
                        <span className="muted small-text"> in {parentPath(item.originalPath)}</span>
                      </span>
                    </div>
                    <div className="row-actions stacked">{actions}</div>
                  </td>
                  <td className="num muted">{item.kind === "file" ? formatSize(item.size) : "—"}</td>
                  <td className="muted hide-sm">{formatDate(item.deletedAt)}</td>
                  <td className="row-actions hide-sm">{actions}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}

      {dialog?.kind === "rename-restore" && (
        <PromptDialog
          title="Name already taken"
          label={`Something else is now at ${dialog.item.originalPath}. Restore as:`}
          initial={restoredName(baseName(dialog.item.originalPath))}
          confirmLabel="Restore"
          validate={validateName}
          onClose={() => setDialog(null)}
          onSubmit={(name) => restore(dialog.item, joinPath(parentPath(dialog.item.originalPath), name))}
        />
      )}
      {dialog?.kind === "purge" && (
        <ConfirmDialog
          title={`Delete ${dialog.item.name} forever?`}
          message="This can't be undone."
          confirmLabel="Delete forever"
          danger
          onClose={() => setDialog(null)}
          onConfirm={async () => {
            await api.unwrap(
              api.client.DELETE("/drive/{space}/trash/{id}", { params: { path: { space, id: dialog.item.id } } }),
            );
            await load();
          }}
        />
      )}
      {dialog?.kind === "empty" && (
        <ConfirmDialog
          title="Empty the trash?"
          message="Everything in the trash will be deleted forever. This can't be undone."
          confirmLabel="Empty trash"
          danger
          onClose={() => setDialog(null)}
          onConfirm={async () => {
            await api.unwrap(api.client.DELETE("/drive/{space}/trash", { params: { path: { space } } }));
            await load();
          }}
        />
      )}
    </section>
  );
}
