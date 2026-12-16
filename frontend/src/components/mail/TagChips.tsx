import { cn } from "@/lib/utils";
import { Tag } from "lucide-react";
import { Chip } from "@/components/ui/Chip";
import type { MessageTag } from "@/types/tag";
import { ActionTooltip, ActionTooltipProvider } from "./ActionTooltip";

const MAX_VISIBLE_TAGS = 6;

// Query the space left after the sender, date and row controls. Each step
// leaves room for the subject, one more 5rem chip and the overflow count.
const compactChipWidths = [
  "@min-[16rem]/compact-tags:inline-flex",
  "@min-[22rem]/compact-tags:inline-flex",
  "@min-[28rem]/compact-tags:inline-flex",
  "@min-[34rem]/compact-tags:inline-flex",
  "@min-[40rem]/compact-tags:inline-flex",
  "@min-[46rem]/compact-tags:inline-flex",
];

const compactCountWidths = [
  "@min-[16rem]/compact-tags:@max-[22rem]/compact-tags:inline",
  "@min-[22rem]/compact-tags:@max-[28rem]/compact-tags:inline",
  "@min-[28rem]/compact-tags:@max-[34rem]/compact-tags:inline",
  "@min-[34rem]/compact-tags:@max-[40rem]/compact-tags:inline",
  "@min-[40rem]/compact-tags:@max-[46rem]/compact-tags:inline",
  "@min-[46rem]/compact-tags:inline",
];

export function TagChips({
  tags,
  className,
  compact = false,
  describedByRow = false,
}: {
  tags: MessageTag[] | undefined;
  className?: string;
  compact?: boolean;
  describedByRow?: boolean;
}) {
  if (!tags?.length) return null;

  const names = tags.map((tag) => tag.name).join(", ");
  const visibleTags = tags.slice(0, MAX_VISIBLE_TAGS);

  return (
    <ActionTooltipProvider>
      <ActionTooltip label={names}>
        <span
          aria-hidden={describedByRow || undefined}
          className={cn("flex h-4 min-w-0 items-center gap-1 overflow-hidden", className)}
        >
          {compact && (
            <span className="flex min-w-0 gap-0.5 overflow-hidden @min-[16rem]/compact-tags:hidden">
              {tags.map((tag) => (
                <span key={tag.id} className="size-2 shrink-0 rounded-full" style={{ backgroundColor: tag.color }} />
              ))}
            </span>
          )}
          {visibleTags.map((tag, index) => (
            <Chip
              key={tag.id}
              variant="muted"
              icon={<Tag className="size-3 shrink-0" style={{ color: tag.color }} aria-hidden />}
              className={cn(
                "min-w-0 max-w-40 gap-0.5 overflow-hidden px-1 py-0 text-foreground",
                compact && cn("hidden max-w-40 shrink-0", compactChipWidths[index]),
              )}
            >
              <span className="truncate">{tag.name}</span>
            </Chip>
          ))}
          {compact ? (
            compactCountWidths.slice(0, tags.length - 1).map((width, index) => (
              <span key={width} className={cn("hidden shrink-0 text-xs text-muted-foreground", width)} aria-hidden>
                +{tags.length - index - 1}
              </span>
            ))
          ) : tags.length > MAX_VISIBLE_TAGS && (
            <span className="shrink-0 text-xs text-muted-foreground" aria-hidden>+{tags.length - MAX_VISIBLE_TAGS}</span>
          )}
        </span>
      </ActionTooltip>
    </ActionTooltipProvider>
  );
}
