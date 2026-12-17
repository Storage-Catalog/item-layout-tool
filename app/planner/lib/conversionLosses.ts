import type { ConversionLoss } from "./schematicCodec";

export type ConversionLossSeverity = ConversionLoss["severity"];

/** A block, item or entity id a message was about, and how many times. */
export type ConversionLossSubject = {
  id: string;
  count: number;
};

/**
 * One thing the conversion said, with the ids it said it about: "minecraft:barrel has no pre-1.13 block form" and
 * "minecraft:observer has no pre-1.13 block form" are one message with two subjects.
 */
export type ConversionLossMessage = {
  message: string;
  count: number;
  subjects: ConversionLossSubject[];
};

/** The losses of one kind and severity, in words a player reads. */
export type ConversionLossGroup = {
  key: string;
  severity: ConversionLossSeverity;
  title: string;
  explanation: string;
  count: number;
  messages: ConversionLossMessage[];
};

export type ConversionLossSummary = {
  lossCount: number;
  approximatedCount: number;
  groups: ConversionLossGroup[];
};

/** The library's loss kinds (`schematic-io/src/dataconverter/loss.rs` `LossKind::as_str`). */
const KIND_TEXT: Record<string, { title: string; explanation: (gameVersion: string) => string }> = {
  flattening_unknown_block: {
    title: "Blocks with no older equivalent",
    explanation: (v) =>
      `These blocks have no form in Minecraft ${v}. They keep their modern names, which ${v} does not recognise, so they will not place.`,
  },
  flattening_ambiguous: {
    title: "Simplified block states",
    explanation: (v) =>
      `Minecraft ${v} stores these blocks with fewer details, so some of their properties were dropped or a close match was picked.`,
  },
  item_flattening_damage: {
    title: "Item variants restored by guess",
    explanation: (v) =>
      `Minecraft ${v} tells some items apart by a damage value. The most likely value was written, which is right for ordinary items.`,
  },
  component_dropped: {
    title: "Item data dropped",
    explanation: (v) => `Some item data has no equivalent in Minecraft ${v} and was left out.`,
  },
  entity_merge_ambiguous: {
    title: "Entities matched to an older type",
    explanation: (v) => `Minecraft ${v} had several types where there is one now; the closest one was picked.`,
  },
  rename_ambiguous: {
    title: "Names matched to an older name",
    explanation: (v) => `Several older names became one name later; the usual Minecraft ${v} name was picked.`,
  },
  fingerprint_collapse: {
    title: "Summarised data",
    explanation: () => "Some data was stored in a shortened form that cannot be fully expanded again.",
  },
  unsupported_in_target: {
    title: "Removed: not in this version",
    explanation: (v) => `Minecraft ${v} has no way to store these, so they were left out of the file.`,
  },
};

function kindText(
  kind: string,
  severity: ConversionLossSeverity,
  gameVersion: string,
): { title: string; explanation: string } {
  // The library also files best-effort substitutes under this kind; nothing was removed then.
  if (kind === "unsupported_in_target" && severity !== "loss") {
    return {
      title: "Adjusted to fit this version",
      explanation: `Minecraft ${gameVersion} cannot store these exactly, so the closest it can was written.`,
    };
  }
  const known = KIND_TEXT[kind];
  if (known) {
    return { title: known.title, explanation: known.explanation(gameVersion) };
  }
  return {
    title: "Other approximations",
    explanation: `Some data had to be adjusted to fit Minecraft ${gameVersion}.`,
  };
}

/** A detail that starts with a namespaced id (`minecraft:barrel has no …`, `minecraft:redstone: restored …`). */
const SUBJECT_PREFIX = /^([a-z0-9_.-]+:[a-z0-9_./-]+)(?::\s+|\s+)([\s\S]+)$/;

/** Split a detail into the id it is about (if it starts with one) and the message about it. */
function splitDetail(detail: string): { subject: string | null; message: string } {
  const match = SUBJECT_PREFIX.exec(detail.trim());
  if (!match) {
    return { subject: null, message: detail.trim() };
  }
  const message = match[2];
  return { subject: match[1], message: message.charAt(0).toUpperCase() + message.slice(1) };
}

type MessageBuilder = ConversionLossMessage & { subjectIndex: Map<string, ConversionLossSubject> };
type GroupBuilder = Omit<ConversionLossGroup, "messages"> & { messageIndex: Map<string, MessageBuilder> };

/**
 * Group a conversion's loss report for the user: one group per kind and severity (data lost before data
 * approximated, larger groups first); within a group, one message per distinct sentence, listing the ids it was
 * said about.
 */
export function summarizeConversionLosses(
  losses: ConversionLoss[],
  gameVersion: string,
): ConversionLossSummary {
  const groups = new Map<string, GroupBuilder>();
  for (const loss of losses) {
    const key = `${loss.severity}:${loss.kind}`;
    let group = groups.get(key);
    if (!group) {
      group = {
        key,
        severity: loss.severity,
        ...kindText(loss.kind, loss.severity, gameVersion),
        count: 0,
        messageIndex: new Map(),
      };
      groups.set(key, group);
    }
    group.count += 1;

    const { subject, message } = splitDetail(loss.detail);
    let entry = group.messageIndex.get(message);
    if (!entry) {
      entry = { message, count: 0, subjects: [], subjectIndex: new Map() };
      group.messageIndex.set(message, entry);
    }
    entry.count += 1;
    if (subject) {
      const existing = entry.subjectIndex.get(subject);
      if (existing) {
        existing.count += 1;
      } else {
        const created = { id: subject, count: 1 };
        entry.subjectIndex.set(subject, created);
        entry.subjects.push(created);
      }
    }
  }

  const ordered: ConversionLossGroup[] = Array.from(groups.values(), (group) => ({
    key: group.key,
    severity: group.severity,
    title: group.title,
    explanation: group.explanation,
    count: group.count,
    messages: Array.from(group.messageIndex.values(), (entry) => ({
      message: entry.message,
      count: entry.count,
      subjects: [...entry.subjects].sort((a, b) => a.id.localeCompare(b.id)),
    })).sort((a, b) => b.count - a.count),
  })).sort((a, b) => {
    if (a.severity !== b.severity) {
      return a.severity === "loss" ? -1 : 1;
    }
    return b.count - a.count;
  });

  return {
    lossCount: losses.filter((loss) => loss.severity === "loss").length,
    approximatedCount: losses.filter((loss) => loss.severity !== "loss").length,
    groups: ordered,
  };
}
