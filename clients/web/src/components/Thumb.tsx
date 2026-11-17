import { useEffect, useRef, useState } from "react";

/** Icon for a file type (used when there's no thumbnail). */
export function iconFor(mime?: string, folder = false): string {
  if (folder) return "📁";
  if (!mime) return "📄";
  if (mime.startsWith("image/")) return "🖼️";
  if (mime.startsWith("video/")) return "🎬";
  if (mime.startsWith("audio/")) return "🎵";
  if (mime === "application/pdf") return "📕";
  if (mime.includes("zip") || mime.includes("compressed")) return "🗜️";
  return "📄";
}

export function hasThumbnail(mime?: string): boolean {
  return !!mime && ((mime.startsWith("image/") && mime !== "image/svg+xml") || mime.startsWith("video/"));
}

/**
 * A thumbnail loaded with `load` (authenticated) once it scrolls into view;
 * shows `icon` until then or if there is none.
 */
export function Thumb({ load, icon }: { load: () => Promise<Blob | null>; icon: string }) {
  const ref = useRef<HTMLSpanElement>(null);
  const [url, setUrl] = useState<string | null>(null);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    let objectUrl: string | null = null;
    let cancelled = false;
    const start = () => {
      load()
        .then((blob) => {
          if (blob && !cancelled) {
            objectUrl = URL.createObjectURL(blob);
            setUrl(objectUrl);
          }
        })
        .catch(() => {});
    };
    let observer: IntersectionObserver | null = null;
    if (typeof IntersectionObserver === "undefined") {
      start();
    } else {
      observer = new IntersectionObserver((entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          observer?.disconnect();
          start();
        }
      });
      observer.observe(el);
    }
    return () => {
      cancelled = true;
      observer?.disconnect();
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
    // `load` changes identity every render; the path it closes over is what matters.
  }, []);

  return (
    <span ref={ref} className="icon thumb" aria-hidden>
      {url ? <img src={url} alt="" /> : icon}
    </span>
  );
}

/** Thumbnail from a plain URL (public share pages). */
export function UrlThumb({ src, icon }: { src: string; icon: string }) {
  const [failed, setFailed] = useState(false);
  return (
    <span className="icon thumb" aria-hidden>
      {failed ? icon : <img src={src} alt="" loading="lazy" onError={() => setFailed(true)} />}
    </span>
  );
}
