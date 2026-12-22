import {afterEach,expect,it} from "vitest";
import {reminderChoices,resolveLocalReminder} from "./planningTime";
const original=process.env.TZ;
afterEach(()=>{process.env.TZ=original;});
it("rejects malformed dates and invalid offset selections",()=>{process.env.TZ="UTC";expect(reminderChoices("2026-02-30T12:00")).toEqual([]);expect(()=>resolveLocalReminder("bad",0)).toThrow();expect(reminderChoices("2026-12-22T12:00")).toEqual([{at:"2026-12-22T12:00:00+00:00",zone:"UTC",offset_minutes:0}]);});
it("rejects the spring gap and exposes both repeated-hour offsets",()=>{process.env.TZ="America/New_York";expect(reminderChoices("2026-03-08T02:30")).toEqual([]);const choices=reminderChoices("2026-11-01T01:30");expect(choices.map(c=>c.offset_minutes)).toEqual([-300,-240]);expect(Date.parse(choices[0].at)-Date.parse(choices[1].at)).toBe(3600000);});
it("preserves years below 100 without Date constructor normalization",()=>{process.env.TZ="UTC";expect(resolveLocalReminder("0099-01-01T12:00",0).at).toBe("0099-01-01T12:00:00+00:00");});
