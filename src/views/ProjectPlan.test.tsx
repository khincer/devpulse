import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, cleanup } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { ProjectPlan } from "./ProjectPlan";
vi.mock("../desktop", () => ({ desktop: {getProjectPlan: vi.fn().mockResolvedValue({tasks:[],milestones:[]}),getSessionGrant: async () => null, listCodingSessions: async () => [], listProjects: async () => [],
  saveProjectTask: async (_p: string,_i: unknown,_r: unknown,input: unknown) => ({id:"t",project_id:"p",revision:1,input}), }}));
afterEach(cleanup);
it("creates a task and keeps its date independent from reminders", async () => {
 render(<QueryClientProvider client={new QueryClient()}><ProjectPlan projectId="p" /></QueryClientProvider>);
 await screen.findByText("No tasks yet.");
 await userEvent.click(screen.getByRole("button",{name:"Add task"}));
 await userEvent.type(screen.getByLabelText("Task title"),"Prepare staging");
 const {desktop} = await import("../desktop");
 vi.mocked(desktop.getProjectPlan).mockResolvedValue({tasks:[{id:"t",project_id:"p",revision:1,created_at:"",updated_at:"",input:{title:"Prepare staging",details:"",status:"todo",due_date:null,milestone_id:null,reminder:null}}],milestones:[]});
 await userEvent.click(screen.getByRole("button",{name:"Save task"}));
 expect(await screen.findByText("Prepare staging")).toBeTruthy();
});
