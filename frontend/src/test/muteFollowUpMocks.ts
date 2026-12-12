/**
 * Stand-ins for hooks/useMute and hooks/useFollowUps in component tests that
 * render without a QueryClient (or mock react-query): nothing is muted and
 * there are no follow-up reminders.
 *
 *   vi.mock("@/hooks/useMute", async () => (await import("@/test/muteFollowUpMocks")).muteModule);
 *   vi.mock("@/hooks/useFollowUps", async () => (await import("@/test/muteFollowUpMocks")).followUpModule);
 */
const noop = () => {};

export const muteModule = {
  mutedKey: (folder: string, uid: number) => `${folder}\u0000${uid}`,
  useMutedThreads: () => ({ data: undefined }),
  useMutedMessages: () => new Map<string, string>(),
  useMute: () => ({ mutate: noop, mutateAsync: async () => ({ thread_ids: [], archived_message_ids: [] }) }),
  useUnmute: () => ({ mutate: noop }),
  useMuteWithUndo: () => noop,
  useUnmuteNow: () => noop,
};

export const followUpModule = {
  FOLLOW_UP_DAYS: [1, 2, 3, 5, 7, 14] as const,
  useFollowUpList: () => ({ data: undefined }),
  useFollowUps: () => new Map(),
  useFollowUpFor: () => undefined,
  useSetFollowUp: () => noop,
  useRemoveFollowUp: () => noop,
};
