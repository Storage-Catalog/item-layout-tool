"use client";

import { useCallback, useEffect, useRef, useState } from "react";

export type PlannerNoticeTone = "error" | "info";

export type PlannerNotice = {
  id: number;
  tone: PlannerNoticeTone;
  title: string;
  message?: string;
};

/** How long a notice stays before it dismisses itself. */
const NOTICE_DURATION_MS: Record<PlannerNoticeTone, number> = {
  info: 5000,
  error: 9000,
};

/** The planner's in-page notices (in place of `window.alert`): show one with `notify`. */
export function usePlannerNotices(): {
  notices: PlannerNotice[];
  notify: (notice: Omit<PlannerNotice, "id">) => void;
  dismiss: (id: number) => void;
} {
  const [notices, setNotices] = useState<PlannerNotice[]>([]);
  const nextId = useRef(1);

  const dismiss = useCallback((id: number) => {
    setNotices((current) => current.filter((notice) => notice.id !== id));
  }, []);

  const notify = useCallback((notice: Omit<PlannerNotice, "id">) => {
    const id = nextId.current;
    nextId.current += 1;
    setNotices((current) => {
      // The same notice again replaces the first, so repeating an action does not stack copies.
      const others = current.filter(
        (existing) => existing.title !== notice.title || existing.message !== notice.message,
      );
      return [...others, { ...notice, id }].slice(-4);
    });
  }, []);

  return { notices, notify, dismiss };
}

const TONE_STYLE: Record<PlannerNoticeTone, { card: string; icon: string; title: string }> = {
  error: {
    card: "border-[rgba(156,55,42,0.42)] bg-[linear-gradient(180deg,rgba(255,249,246,0.98)_0%,rgba(252,236,229,0.98)_100%)] dark:border-[rgba(214,118,110,0.5)] dark:bg-[linear-gradient(180deg,rgba(50,30,34,0.98)_0%,rgba(36,24,30,0.98)_100%)]",
    icon: "bg-[rgba(192,69,47,0.14)] text-[#b23a26] dark:bg-[rgba(236,125,107,0.16)] dark:text-[#f0907f]",
    title: "text-[#5a241b] dark:text-[#ffd9d4]",
  },
  info: {
    card: "border-[rgba(126,101,67,0.42)] bg-[linear-gradient(180deg,rgba(255,252,244,0.98)_0%,rgba(248,239,222,0.98)_100%)] dark:border-[rgba(116,142,178,0.5)] dark:bg-[linear-gradient(180deg,rgba(25,38,57,0.98)_0%,rgba(17,27,41,0.98)_100%)]",
    icon: "bg-[rgba(61,116,87,0.14)] text-[#2b6a4b] dark:bg-[rgba(98,205,176,0.14)] dark:text-[#86dcc4]",
    title: "text-[#3b3126] dark:text-[#dbe6f7]",
  },
};

function NoticeIcon({ tone }: { tone: PlannerNoticeTone }) {
  return (
    <svg viewBox="0 0 20 20" className="h-4 w-4" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <circle cx="10" cy="10" r="7.2" />
      {tone === "error" ? (
        <>
          <path d="M10 6.4v4.2" />
          <path d="M10 13.6h.01" />
        </>
      ) : (
        <>
          <path d="M10 9.2v4.4" />
          <path d="M10 6.4h.01" />
        </>
      )}
    </svg>
  );
}

function NoticeCard({ notice, onDismiss }: { notice: PlannerNotice; onDismiss: (id: number) => void }) {
  const [isPaused, setIsPaused] = useState(false);
  const style = TONE_STYLE[notice.tone];

  useEffect(() => {
    if (isPaused) {
      return;
    }
    const timer = window.setTimeout(() => onDismiss(notice.id), NOTICE_DURATION_MS[notice.tone]);
    return () => window.clearTimeout(timer);
  }, [isPaused, notice.id, notice.tone, onDismiss]);

  return (
    <div
      role={notice.tone === "error" ? "alert" : "status"}
      className={`pointer-events-auto flex w-full animate-planner-toast-in items-start gap-2.5 rounded-[0.7rem] border px-3 py-2.5 shadow-[0_10px_26px_rgba(40,30,16,0.2)] dark:shadow-[0_14px_30px_rgba(4,8,16,0.5)] ${style.card}`}
      onPointerEnter={() => setIsPaused(true)}
      onPointerLeave={() => setIsPaused(false)}
    >
      <span className={`mt-[0.05rem] grid h-7 w-7 shrink-0 place-items-center rounded-full ${style.icon}`}>
        <NoticeIcon tone={notice.tone} />
      </span>
      <div className="min-w-0 flex-1 pt-[0.15rem]">
        <p className={`m-0 text-[0.84rem] font-bold leading-tight ${style.title}`}>{notice.title}</p>
        {notice.message ? (
          <p className="m-0 mt-0.5 text-[0.76rem] leading-[1.4] text-[#5f5446] [overflow-wrap:anywhere] dark:text-[#a8b9d1]">
            {notice.message}
          </p>
        ) : null}
      </div>
      <button
        type="button"
        aria-label="Dismiss"
        className="-mr-1 -mt-0.5 grid h-6 w-6 shrink-0 place-items-center rounded-[0.35rem] text-[#7a6a55] hover:bg-[rgba(122,99,66,0.12)] hover:text-[#3b2f22] dark:text-[#8fa4c1] dark:hover:bg-[rgba(148,173,209,0.14)] dark:hover:text-[#e2ecfa]"
        onClick={() => onDismiss(notice.id)}
      >
        <svg viewBox="0 0 16 16" className="h-3.5 w-3.5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" aria-hidden="true">
          <path d="M4 4l8 8M12 4l-8 8" />
        </svg>
      </button>
    </div>
  );
}

/** The notice stack, at the bottom of the page (clear of the toolbar and the view controls). */
export function PlannerNotices({
  notices,
  onDismiss,
}: {
  notices: PlannerNotice[];
  onDismiss: (id: number) => void;
}) {
  return (
    <div
      className="pointer-events-none fixed inset-x-0 bottom-5 z-90 flex justify-center px-4"
      aria-live="polite"
      data-no-pan
    >
      <div className="grid w-full max-w-sm gap-2">
        {notices.map((notice) => (
          <NoticeCard key={notice.id} notice={notice} onDismiss={onDismiss} />
        ))}
      </div>
    </div>
  );
}
