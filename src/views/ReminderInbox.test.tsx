import {QueryClient,QueryClientProvider} from "@tanstack/react-query";
import {render,screen,cleanup} from "@testing-library/react";
import {afterEach,it,expect,vi} from "vitest";
import {ReminderInbox} from "./ReminderInbox";
const inbox=vi.hoisted(()=>({items:[] as unknown[]}));
vi.mock("../desktop",()=>({desktop:{listReminderInbox:async()=>inbox.items}}));
afterEach(()=>{cleanup();inbox.items=[];});
it("lists each reminder as a named row with its actions",async()=>{
  inbox.items=[{id:"o",project_id:"p",task_id:"t",reminder_revision:1,title:"Write docs",scheduled_at:"2026-12-28T14:30:00Z",processed_at:"2026-12-28T14:30:00Z",acknowledged_at:null,actionable:true}];
  render(<QueryClientProvider client={new QueryClient()}><ReminderInbox onOpenTask={()=>undefined}/></QueryClientProvider>);
  const row=(await screen.findByRole("heading",{level:2,name:"Write docs"})).closest("li")!;
  expect([...row.querySelectorAll("button")].map(button=>button.textContent)).toEqual(["Open task","Dismiss","Snooze"]);
  expect(screen.getByText(/^1 reminder to review/)).toBeTruthy();
});
it("explains delivery limitations and empty inbox",async()=>{render(<QueryClientProvider client={new QueryClient()}><ReminderInbox onOpenTask={()=>undefined}/></QueryClientProvider>);expect(await screen.findByText("No reminders to review.")).toBeTruthy();expect(screen.getByText(/Quit stops reminder processing/)).toBeTruthy();});
