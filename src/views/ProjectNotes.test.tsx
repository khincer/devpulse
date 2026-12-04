import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { ProjectNotes } from "./ProjectNotes";

afterEach(cleanup);

function setup(firstNote: string | null = null) {
  const getProjectNote = vi.fn(async (projectId: string) => projectId === "first" ? firstNote : null);
  const saveProjectNote = vi.fn(async (_projectId: string, text: string): Promise<string | null> => text.trim() ? text : null);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = (projectId: string) => (
    <QueryClientProvider client={client}>
      <ProjectNotes projectId={projectId} getProjectNote={getProjectNote} saveProjectNote={saveProjectNote} />
    </QueryClientProvider>
  );
  const { rerender } = render(view("first"));
  return { user: userEvent.setup(), saveProjectNote, select: (id: string) => rerender(view(id)) };
}

async function edit(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: "Edit note" }));
  return screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Project note" });
}

it("shows an empty state and saves literal note text", async () => {
  const { user, saveProjectNote } = setup();
  expect(await screen.findByText("No note for this project.")).toBeTruthy();
  const textarea = await edit(user);
  expect(document.activeElement).toBe(textarea);
  fireEvent.change(textarea, { target: { value: "<b>Staging</b>" } });
  await user.click(screen.getByRole("button", { name: "Save note" }));

  await screen.findByText("<b>Staging</b>");
  expect(saveProjectNote).toHaveBeenCalledExactlyOnceWith("first", "<b>Staging</b>");
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Edit note" })));
});

it("cancels editing without updating the saved note", async () => {
  const { user, saveProjectNote } = setup("Original note");
  const textarea = await edit(user);
  fireEvent.change(textarea, { target: { value: "Discard me" } });
  await user.click(screen.getByRole("button", { name: "Cancel" }));

  expect(await screen.findByText("Original note")).toBeTruthy();
  expect(saveProjectNote).not.toHaveBeenCalled();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Edit note" }));
});

it("preserves the draft after a failed save", async () => {
  const { user, saveProjectNote } = setup("Saved note");
  saveProjectNote.mockRejectedValueOnce(new Error("Local storage is unavailable."));
  const textarea = await edit(user);
  fireEvent.change(textarea, { target: { value: "Keep this draft" } });
  await user.click(screen.getByRole("button", { name: "Save note" }));

  expect((await screen.findByRole("alert")).textContent).toBe("Local storage is unavailable.");
  expect(textarea.value).toBe("Keep this draft");
  expect(screen.getByRole<HTMLButtonElement>("button", { name: "Save note" }).disabled).toBe(false);
});

it("enforces the limit using Unicode scalars", async () => {
  const { user, saveProjectNote } = setup();
  const textarea = await edit(user);
  const save = screen.getByRole<HTMLButtonElement>("button", { name: "Save note" });
  fireEvent.change(textarea, { target: { value: "🦀".repeat(2_001) } });
  expect(save.disabled).toBe(true);
  fireEvent.change(textarea, { target: { value: "🦀".repeat(2_000) } });
  expect(save.disabled).toBe(false);
  await user.click(save);

  expect(saveProjectNote).toHaveBeenCalledExactlyOnceWith("first", "🦀".repeat(2_000));
});

it("keeps a completed save attached to its original project after a switch", async () => {
  const { user, saveProjectNote, select } = setup();
  let finishSave!: (value: string | null) => void;
  saveProjectNote.mockReturnValueOnce(new Promise((resolve) => { finishSave = resolve; }));
  const textarea = await edit(user);
  fireEvent.change(textarea, { target: { value: "Only for first project" } });
  await user.click(screen.getByRole("button", { name: "Save note" }));
  await waitFor(() => expect(saveProjectNote).toHaveBeenCalledTimes(1));
  select("second");
  await screen.findByText("No note for this project.");
  await act(async () => finishSave("Only for first project"));

  expect(screen.queryByText("Only for first project")).toBeNull();
  select("first");
  expect(await screen.findByText("Only for first project")).toBeTruthy();
});
