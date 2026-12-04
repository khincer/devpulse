import { useEffect, useId, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ErrorNotice } from "../ui";
import "./ProjectNotes.css";

const noteLimit = 2_000;
const noteKey = (projectId: string) => ["project-note", projectId] as const;

type NoteProps = {
  projectId: string;
  getProjectNote: (projectId: string) => Promise<string | null>;
  saveProjectNote: (projectId: string, text: string) => Promise<string | null>;
};

export function ProjectNotes(props: NoteProps) {
  return <ProjectNoteEditor key={props.projectId} {...props} />;
}

function ProjectNoteEditor({ projectId, getProjectNote, saveProjectNote }: NoteProps) {
  const client = useQueryClient();
  const headingId = useId();
  const editorId = useId();
  const limitId = useId();
  const editButton = useRef<HTMLButtonElement>(null);
  const restoreFocus = useRef(false);
  const [draft, setDraft] = useState<string | null>(null);
  const note = useQuery({
    queryKey: noteKey(projectId),
    queryFn: () => getProjectNote(projectId),
    staleTime: Infinity,
  });
  const save = useMutation({
    mutationFn: ({ id, text }: { id: string; text: string }) => saveProjectNote(id, text),
    onSuccess: (value, { id }) => client.setQueryData(noteKey(id), value),
  });
  const editing = draft !== null;
  const overLimit = draft !== null && Array.from(draft).length > noteLimit;

  useEffect(() => {
    if (!editing && restoreFocus.current) {
      restoreFocus.current = false;
      editButton.current?.focus();
    }
  }, [editing]);

  function closeEditor() {
    restoreFocus.current = true;
    setDraft(null);
  }

  return (
    <section className="panel project-notes" aria-labelledby={headingId}>
      <div className="panel-heading">
        <div>
          <h2 id={headingId}>Notes</h2>
          <p>Saved on this device for this project.</p>
        </div>
        {note.isSuccess && !editing && (
          <button ref={editButton} type="button" className="button secondary" onClick={() => {
            save.reset();
            setDraft(note.data ?? "");
          }}>Edit note</button>
        )}
      </div>
      {note.isPending && <p className="section-note" role="status">Loading note…</p>}
      {note.isError && (
        <div className="request-error">
          <ErrorNotice error={note.error} />
          <button type="button" className="button secondary" onClick={() => void note.refetch()}>Retry note</button>
        </div>
      )}
      {note.isSuccess && draft === null && (
        <p className="section-note project-note-text">{note.data ?? "No note for this project."}</p>
      )}
      {draft !== null && (
        <form className="project-note-editor section-note" onSubmit={(event) => {
          event.preventDefault();
          if (overLimit || save.isPending) return;
          save.mutate({ id: projectId, text: draft }, { onSuccess: closeEditor });
        }}>
          <label htmlFor={editorId}>Project note</label>
          <textarea id={editorId} rows={5} value={draft} autoFocus readOnly={save.isPending}
            aria-describedby={limitId} aria-invalid={overLimit || undefined}
            onChange={(event) => setDraft(event.target.value)} />
          <p id={limitId} className={overLimit ? "warning-text" : undefined}>
            {overLimit ? "Notes cannot exceed 2,000 characters." : "Limit: 2,000 characters."}
          </p>
          <ErrorNotice error={save.error} />
          <div className="project-note-actions">
            <button type="submit" className="button primary" disabled={overLimit || save.isPending}>
              {save.isPending ? "Saving note…" : "Save note"}
            </button>
            <button type="button" className="button secondary" disabled={save.isPending} onClick={closeEditor}>Cancel</button>
          </div>
        </form>
      )}
    </section>
  );
}
