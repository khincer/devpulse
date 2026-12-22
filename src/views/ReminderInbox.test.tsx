import {QueryClient,QueryClientProvider} from "@tanstack/react-query";
import {render,screen,cleanup} from "@testing-library/react";
import {afterEach,it,expect,vi} from "vitest";
import {ReminderInbox} from "./ReminderInbox";
vi.mock("../desktop",()=>({desktop:{listReminderInbox:async()=>[]}}));
afterEach(cleanup);
it("explains delivery limitations and empty inbox",async()=>{render(<QueryClientProvider client={new QueryClient()}><ReminderInbox onOpenTask={()=>undefined}/></QueryClientProvider>);expect(await screen.findByText("No reminders to review.")).toBeTruthy();expect(screen.getByText(/Quit stops reminder processing/)).toBeTruthy();});
