"use client";

import { Fragment, useEffect, useMemo, useState, type ReactNode } from "react";
import {
  summarizeConversionLosses,
  type ConversionLossGroup,
  type ConversionLossMessage,
  type ConversionLossSeverity,
} from "../lib/conversionLosses";
import type { ConversionLoss } from "../lib/schematicCodec";

type ConversionLossDialogProps = {
  gameVersion: string;
  /** What is being exported, e.g. "Litematic: Item Frames". */
  exportLabel: string;
  losses: ConversionLoss[];
  onCancel: () => void;
  onDownload: () => void;
};

/** Messages a group shows before "Show more". */
const COLLAPSED_MESSAGE_COUNT = 3;
/** Id chips a message shows before "+N more". */
const COLLAPSED_SUBJECT_COUNT = 16;

const LINK_BUTTON_CLASS =
  "rounded-[0.3rem] px-1 py-[0.1rem] text-[0.72rem] font-semibold text-[#5b4a33] underline decoration-[rgba(91,74,51,0.35)] underline-offset-2 hover:text-[#2f251b] dark:text-[#a9c3e6] dark:decoration-[rgba(169,195,230,0.35)] dark:hover:text-[#e2ecfa]";

const CHIP_CLASS =
  "inline-flex items-center gap-1 rounded-[0.3rem] border border-[rgba(122,99,66,0.18)] bg-[rgba(255,255,255,0.7)] px-[0.32rem] py-[0.04rem] font-mono text-[0.7rem] leading-[1.35] text-[#3b2f22] dark:border-[rgba(148,173,209,0.2)] dark:bg-[rgba(148,173,209,0.1)] dark:text-[#dce8f8]";

const COUNT_CLASS =
  "shrink-0 rounded-full bg-[rgba(122,99,66,0.12)] px-[0.38rem] text-[0.68rem] font-semibold tabular-nums text-[#6c5f4e] dark:bg-[rgba(148,173,209,0.14)] dark:text-[#a9bbd3]";

const SEVERITY_STYLE: Record<
  ConversionLossSeverity,
  { label: string; badge: string; dot: string; card: string }
> = {
  loss: {
    label: "Lost",
    badge:
      "border-[rgba(156,55,42,0.4)] bg-[rgba(255,232,226,0.95)] text-[#7c2217] dark:border-[rgba(214,118,110,0.5)] dark:bg-[rgba(98,38,38,0.7)] dark:text-[#ffd2cc]",
    dot: "bg-[#c0452f] dark:bg-[#ec7d6b]",
    card: "border-[rgba(156,55,42,0.26)] bg-[rgba(255,246,242,0.8)] dark:border-[rgba(214,118,110,0.3)] dark:bg-[rgba(64,32,36,0.45)]",
  },
  approximated: {
    label: "Approximated",
    badge:
      "border-[rgba(166,112,24,0.42)] bg-[rgba(255,243,214,0.95)] text-[#6f4a0c] dark:border-[rgba(222,172,82,0.5)] dark:bg-[rgba(87,64,22,0.7)] dark:text-[#f8deac]",
    dot: "bg-[#c88a1e] dark:bg-[#e7b85c]",
    card: "border-[rgba(166,112,24,0.24)] bg-[rgba(255,250,236,0.8)] dark:border-[rgba(222,172,82,0.26)] dark:bg-[rgba(58,48,30,0.45)]",
  },
};

/** The message text, with namespaced ids (`minecraft:barrel`) set as code. */
function MessageText({ text }: { text: string }): ReactNode {
  const parts = text.split(/([a-z0-9_.-]+:[a-z0-9_./-]+)/g);
  return parts.map((part, index) =>
    index % 2 === 1 ? (
      <code
        key={index}
        className="rounded-[0.25rem] bg-[rgba(122,99,66,0.12)] px-[0.22rem] py-[0.02rem] font-mono text-[0.72rem] text-[#3b2f22] dark:bg-[rgba(148,173,209,0.16)] dark:text-[#dce8f8]"
      >
        {part.replace(/^minecraft:/, "")}
      </code>
    ) : (
      <Fragment key={index}>{part}</Fragment>
    ),
  );
}

function LossMessageItem({ message, dotClass }: { message: ConversionLossMessage; dotClass: string }) {
  const [showAllSubjects, setShowAllSubjects] = useState(false);
  const subjects = showAllSubjects ? message.subjects : message.subjects.slice(0, COLLAPSED_SUBJECT_COUNT);
  const hiddenSubjects = message.subjects.length - subjects.length;

  return (
    <li className="grid grid-cols-[auto_1fr] gap-x-2 text-[0.76rem] leading-[1.4] text-[#4d4134] dark:text-[#c9d6e8]">
      <span aria-hidden="true" className={`mt-[0.42rem] h-[0.36rem] w-[0.36rem] rounded-full ${dotClass}`} />
      <div className="min-w-0">
        <div className="flex items-start gap-2">
          <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
            <MessageText text={message.message} />
          </span>
          {message.count > 1 ? <span className={COUNT_CLASS}>×{message.count}</span> : null}
        </div>
        {message.subjects.length > 0 ? (
          <div className="mt-1 flex flex-wrap items-center gap-1">
            {subjects.map((subject) => (
              <span key={subject.id} className={CHIP_CLASS} title={subject.id}>
                {subject.id.replace(/^minecraft:/, "")}
                {subject.count > 1 ? (
                  <span className="font-sans text-[0.64rem] font-semibold text-[#8a7a63] dark:text-[#8fa4c1]">
                    ×{subject.count}
                  </span>
                ) : null}
              </span>
            ))}
            {message.subjects.length > COLLAPSED_SUBJECT_COUNT ? (
              <button
                type="button"
                className={LINK_BUTTON_CLASS}
                aria-expanded={showAllSubjects}
                onClick={() => setShowAllSubjects((current) => !current)}
              >
                {showAllSubjects ? "Show fewer" : `+${hiddenSubjects} more`}
              </button>
            ) : null}
          </div>
        ) : null}
      </div>
    </li>
  );
}

function LossGroupCard({ group }: { group: ConversionLossGroup }) {
  const [showAllMessages, setShowAllMessages] = useState(false);
  const style = SEVERITY_STYLE[group.severity];
  const messages = showAllMessages ? group.messages : group.messages.slice(0, COLLAPSED_MESSAGE_COUNT);
  const hiddenMessages = group.messages.length - messages.length;

  return (
    <section className={`rounded-[0.6rem] border px-3 py-2.5 ${style.card}`}>
      <div className="flex items-start justify-between gap-2">
        <h4 className="m-0 text-[0.86rem] font-bold leading-tight text-[#3b3126] dark:text-[#e2ebf8]">
          {group.title}
        </h4>
        <span
          className={`inline-flex shrink-0 items-center gap-1 rounded-full border px-[0.45rem] py-[0.08rem] text-[0.66rem] font-bold uppercase tracking-[0.04em] ${style.badge}`}
        >
          {style.label}
          <span className="tabular-nums opacity-80">· {group.count}</span>
        </span>
      </div>
      <p className="m-0 mt-1 text-[0.76rem] leading-[1.4] text-[#6c5f4e] dark:text-[#a9bbd3]">
        {group.explanation}
      </p>
      <ul className="m-0 mt-2 grid list-none gap-2 p-0">
        {messages.map((message) => (
          <LossMessageItem key={message.message} message={message} dotClass={style.dot} />
        ))}
      </ul>
      {group.messages.length > COLLAPSED_MESSAGE_COUNT ? (
        <button
          type="button"
          className={`mt-1.5 ${LINK_BUTTON_CLASS}`}
          aria-expanded={showAllMessages}
          onClick={() => setShowAllMessages((current) => !current)}
        >
          {showAllMessages ? "Show fewer" : `Show ${hiddenMessages} more`}
        </button>
      ) : null}
    </section>
  );
}

/**
 * Shown when an export to an older Minecraft version could not carry everything over: what was lost or
 * approximated, grouped and in plain words, before the user decides whether to download the file.
 */
export function ConversionLossDialog({
  gameVersion,
  exportLabel,
  losses,
  onCancel,
  onDownload,
}: ConversionLossDialogProps) {
  const summary = useMemo(() => summarizeConversionLosses(losses, gameVersion), [losses, gameVersion]);

  useEffect(() => {
    function handleKeyDown(event: KeyboardEvent): void {
      if (event.key === "Escape") {
        event.preventDefault();
        onCancel();
      }
    }
    document.addEventListener("keydown", handleKeyDown);
    return () => document.removeEventListener("keydown", handleKeyDown);
  }, [onCancel]);

  return (
    <div
      className="fixed inset-0 z-80 grid animate-planner-backdrop-in place-items-center bg-[rgba(19,15,10,0.5)] px-4 backdrop-blur-[2px]"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="conversion-loss-title"
      aria-describedby="conversion-loss-description"
      data-no-pan
      onPointerDown={(event) => {
        if (event.target === event.currentTarget) {
          onCancel();
        }
      }}
    >
      <div className="grid max-h-[86vh] w-full max-w-lg animate-planner-dialog-in grid-rows-[auto_1fr_auto] overflow-hidden rounded-[0.9rem] border border-[rgba(126,101,67,0.46)] bg-[linear-gradient(180deg,rgba(255,252,244,0.99)_0%,rgba(247,236,217,0.99)_100%)] shadow-[0_18px_46px_rgba(23,19,13,0.36)] dark:border-[rgba(116,142,178,0.52)] dark:bg-[linear-gradient(180deg,rgba(23,35,53,0.99)_0%,rgba(15,25,38,0.99)_100%)] dark:shadow-[0_22px_50px_rgba(4,8,14,0.56)]">
        <header className="flex gap-3 border-b border-[rgba(126,101,67,0.22)] px-4 pb-3 pt-4 dark:border-[rgba(116,142,178,0.3)]">
          <span
            aria-hidden="true"
            className="grid h-9 w-9 shrink-0 place-items-center rounded-full bg-[rgba(200,138,30,0.16)] text-[#a86b0c] dark:bg-[rgba(231,184,92,0.16)] dark:text-[#e7b85c]"
          >
            <svg viewBox="0 0 20 20" className="h-[1.15rem] w-[1.15rem]" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
              <path d="M10 3.2 17.6 16.4H2.4L10 3.2Z" />
              <path d="M10 8.2v3.6" />
              <path d="M10 14.2h.01" />
            </svg>
          </span>
          <div className="min-w-0">
            <h3
              id="conversion-loss-title"
              className="m-0 text-[1rem] font-bold leading-tight text-[#3b3126] dark:text-[#dbe6f7]"
            >
              Not everything converts to Minecraft {gameVersion}
            </h3>
            <p
              id="conversion-loss-description"
              className="m-0 mt-1 text-[0.8rem] leading-[1.4] text-[#5f5446] dark:text-[#a8b9d1]"
            >
              Layouts are written for the newest Minecraft. Converting this one to {gameVersion} changed the parts
              below; everything else exports as it is.
            </p>
            <div className="mt-2 flex flex-wrap items-center gap-1.5">
              <span className="inline-flex items-center rounded-full border border-[rgba(122,99,66,0.3)] bg-[rgba(255,255,255,0.6)] px-2 py-[0.12rem] text-[0.72rem] font-semibold text-[#5b4a33] dark:border-[rgba(115,136,165,0.4)] dark:bg-[rgba(28,42,61,0.7)] dark:text-[#b9cbe3]">
                {exportLabel}
              </span>
              {summary.lossCount > 0 ? (
                <span className={`inline-flex items-center gap-1.5 rounded-full border px-2 py-[0.12rem] text-[0.72rem] font-semibold ${SEVERITY_STYLE.loss.badge}`}>
                  <span aria-hidden="true" className={`h-[0.4rem] w-[0.4rem] rounded-full ${SEVERITY_STYLE.loss.dot}`} />
                  <span className="tabular-nums">{summary.lossCount}</span> lost
                </span>
              ) : null}
              {summary.approximatedCount > 0 ? (
                <span className={`inline-flex items-center gap-1.5 rounded-full border px-2 py-[0.12rem] text-[0.72rem] font-semibold ${SEVERITY_STYLE.approximated.badge}`}>
                  <span aria-hidden="true" className={`h-[0.4rem] w-[0.4rem] rounded-full ${SEVERITY_STYLE.approximated.dot}`} />
                  <span className="tabular-nums">{summary.approximatedCount}</span> approximated
                </span>
              ) : null}
            </div>
          </div>
        </header>

        <div className="grid min-h-0 content-start gap-2 overflow-y-auto px-4 py-3">
          {summary.groups.map((group) => (
            <LossGroupCard key={group.key} group={group} />
          ))}
        </div>

        <footer className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 border-t border-[rgba(126,101,67,0.22)] px-4 py-3 dark:border-[rgba(116,142,178,0.3)]">
          <p className="m-0 min-w-0 flex-1 basis-48 text-[0.72rem] leading-[1.35] text-[#6c5f4e] dark:text-[#8fa4c1]">
            A newer Minecraft version in the Export menu may convert more of it.
          </p>
          <div className="flex items-center gap-2">
            <button
              type="button"
              autoFocus
              className="rounded-[0.45rem] border border-[rgba(122,99,66,0.45)] bg-[rgba(255,255,255,0.88)] px-3 py-[0.34rem] text-[0.78rem] font-semibold text-[#3b2f22] hover:bg-white dark:border-[rgba(115,136,165,0.55)] dark:bg-[rgba(28,42,61,0.95)] dark:text-[#d5e3f8] dark:hover:bg-[rgba(36,54,78,0.95)]"
              onClick={onCancel}
            >
              Cancel
            </button>
            <button
              type="button"
              className="rounded-[0.45rem] border border-[rgba(61,116,87,0.52)] bg-[rgba(231,250,238,0.95)] px-3 py-[0.34rem] text-[0.78rem] font-semibold text-[#204b35] hover:bg-[rgba(216,246,227,1)] dark:border-[rgba(79,157,139,0.62)] dark:bg-[rgba(28,73,66,0.92)] dark:text-[#bcefe4] dark:hover:bg-[rgba(34,88,79,0.95)]"
              onClick={onDownload}
            >
              Download anyway
            </button>
          </div>
        </footer>
      </div>
    </div>
  );
}
