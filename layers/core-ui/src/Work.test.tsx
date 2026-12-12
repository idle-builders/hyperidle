import { renderToStaticMarkup } from "react-dom/server";
import { expect, test } from "vitest";
import { WorkLanding } from "./Work";

test("shows what belongs in Work when no task is selected", () => {
	expect(renderToStaticMarkup(<WorkLanding />)).toContain("Tasks and their progress show up here.");
});
