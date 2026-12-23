// Agent chat for OpenCode sessions: copy this file into ~/.config/opencode/plugins/ (docs/setup.md).
// After a tool runs, new Hearth mail for this session is appended to that tool's output, so the model sees it
// between two steps without its turn being cut. Hearth itself looks only when mail came or a minute passed, and prints
// nothing for an empty inbox; any failure leaves the tool's output untouched.
// The full path of the program when it is not on PATH.
const HEARTH = "hearth";
const TIMEOUT_MS = 5000;

async function hearthMail(sessionID) {
  const proc = Bun.spawn([HEARTH, "inbox", "--hook=text"], {
    stdin: new Blob([JSON.stringify({ session_id: sessionID })]),
    stdout: "pipe",
    stderr: "ignore",
    windowsHide: true,
  });
  const timer = setTimeout(() => proc.kill(), TIMEOUT_MS);
  try {
    return (await new Response(proc.stdout).text()).trim();
  } finally {
    clearTimeout(timer);
  }
}

export const HearthInbox = async () => ({
  "tool.execute.after": async (input, output) => {
    try {
      if (!input?.sessionID) return;
      const text = await hearthMail(input.sessionID);
      if (text) output.output = `${output.output ?? ""}\n\n${text}`;
    } catch {
      // Never break a tool call over mail.
    }
  },
});
