/**
 * buildAppMenuTemplate() builds the 5 top-level menus (HyperIdle, Edit, View, Window, Help), with
 * and dev-mode-only reload/toggleDevTools items on View.
 */

import type { MenuItemConstructorOptions } from "electron";
import { describe, expect, it, vi } from "vitest";
import { buildAppMenuTemplate } from "../src/app-menu.js";

// ---------------------------------------------------------------------------
// Mock electron — app.name and shell are needed for the template builder.
// buildAppMenuTemplate returns the raw template array without calling
// Menu.buildFromTemplate, so no Menu mock is needed here.
// ---------------------------------------------------------------------------
vi.mock("electron", () => ({
	app: {
		name: "HyperIdle",
	},
	shell: {
		openPath: vi.fn(),
		openExternal: vi.fn(),
	},
}));

const BASE_OPTIONS = {
	isDev: false,
	logDir: "/tmp/logs",
	dataDir: "/tmp/data",
	version: "1.0.0-rc.7",
	platform: "darwin",
};

function findMenu(
	template: MenuItemConstructorOptions[],
	label: string,
): MenuItemConstructorOptions | undefined {
	return template.find((m) => m.label === label);
}

describe("buildAppMenuTemplate — structure", () => {
	it("returns exactly 5 top-level menus", () => {
		const template = buildAppMenuTemplate(BASE_OPTIONS);
		expect(template).toHaveLength(5);
	});

	it("has HyperIdle as the first menu label", () => {
		const template = buildAppMenuTemplate(BASE_OPTIONS);
		// First menu uses app.name which is "HyperIdle" in our mock
		expect(template.at(0)?.label).toBe("HyperIdle");
	});

	it("has Edit, View, Window, Help as the remaining menus in order", () => {
		const template = buildAppMenuTemplate(BASE_OPTIONS);
		const labels = template.slice(1).map((m) => m.label);
		expect(labels).toEqual(["Edit", "View", "Window", "Help"]);
	});
});

describe("buildAppMenuTemplate — HyperIdle menu", () => {
	it("contains about, hide, hideOthers, unhide, quit roles", () => {
		const template = buildAppMenuTemplate(BASE_OPTIONS);
		const appMenu = findMenu(template, "HyperIdle");
		const roles = appMenu?.submenu?.map((item) => item.role).filter(Boolean) ?? [];
		expect(roles).toContain("about");
		expect(roles).toContain("hide");
		expect(roles).toContain("hideOthers");
		expect(roles).toContain("unhide");
		expect(roles).toContain("quit");
	});
});

describe("buildAppMenuTemplate — Edit menu", () => {
	it("contains undo, redo, cut, copy, paste, selectAll roles", () => {
		const template = buildAppMenuTemplate(BASE_OPTIONS);
		const editMenu = findMenu(template, "Edit");
		const roles = editMenu?.submenu?.map((item) => item.role).filter(Boolean) ?? [];
		expect(roles).toContain("undo");
		expect(roles).toContain("redo");
		expect(roles).toContain("cut");
		expect(roles).toContain("copy");
		expect(roles).toContain("paste");
		expect(roles).toContain("selectAll");
	});
});

describe("buildAppMenuTemplate — View menu", () => {
	it("contains togglefullscreen role in production mode", () => {
		const template = buildAppMenuTemplate({ ...BASE_OPTIONS, isDev: false });
		const viewMenu = findMenu(template, "View");
		const roles = viewMenu?.submenu?.map((item) => item.role).filter(Boolean) ?? [];
		expect(roles).toContain("togglefullscreen");
	});

	it("contains resetZoom, zoomIn, zoomOut roles", () => {
		const template = buildAppMenuTemplate(BASE_OPTIONS);
		const viewMenu = findMenu(template, "View");
		const roles = viewMenu?.submenu?.map((item) => item.role).filter(Boolean) ?? [];
		expect(roles).toContain("resetZoom");
		expect(roles).toContain("zoomIn");
		expect(roles).toContain("zoomOut");
	});

	it("includes reload and toggleDevTools in dev mode", () => {
		const template = buildAppMenuTemplate({ ...BASE_OPTIONS, isDev: true });
		const viewMenu = findMenu(template, "View");
		const roles = viewMenu?.submenu?.map((item) => item.role).filter(Boolean) ?? [];
		expect(roles).toContain("reload");
		expect(roles).toContain("toggleDevTools");
	});

	it("does NOT include reload or toggleDevTools in production mode", () => {
		const template = buildAppMenuTemplate({ ...BASE_OPTIONS, isDev: false });
		const viewMenu = findMenu(template, "View");
		const roles = viewMenu?.submenu?.map((item) => item.role).filter(Boolean) ?? [];
		expect(roles).not.toContain("reload");
		expect(roles).not.toContain("toggleDevTools");
	});
});

describe("buildAppMenuTemplate — Window menu", () => {
	it("contains minimize, zoom, close roles", () => {
		const template = buildAppMenuTemplate(BASE_OPTIONS);
		const windowMenu = findMenu(template, "Window");
		const roles = windowMenu?.submenu?.map((item) => item.role).filter(Boolean) ?? [];
		expect(roles).toContain("minimize");
		expect(roles).toContain("zoom");
		expect(roles).toContain("close");
	});
});

describe("buildAppMenuTemplate — Help menu", () => {
	it("contains Open Logs Folder item", () => {
		const template = buildAppMenuTemplate(BASE_OPTIONS);
		const helpMenu = findMenu(template, "Help");
		const logsItem = helpMenu?.submenu?.find((item) => item.label === "Open Logs Folder");
		expect(logsItem?.label).toBe("Open Logs Folder");
	});

	it("contains Open Data Folder item", () => {
		const template = buildAppMenuTemplate(BASE_OPTIONS);
		const helpMenu = findMenu(template, "Help");
		const dataItem = helpMenu?.submenu?.find((item) => item.label === "Open Data Folder");
		expect(dataItem?.label).toBe("Open Data Folder");
	});

	it("Open Logs Folder click opens the logDir path", async () => {
		const { shell } = await import("electron");
		const template = buildAppMenuTemplate({ ...BASE_OPTIONS, logDir: "/tmp/logs" });
		const helpMenu = findMenu(template, "Help");
		const logsItem = helpMenu?.submenu?.find((item) => item.label === "Open Logs Folder");
		logsItem?.click?.();
		expect(shell.openPath).toHaveBeenCalledWith("/tmp/logs");
	});

	it("Open Data Folder click opens the dataDir path", async () => {
		const { shell } = await import("electron");
		const template = buildAppMenuTemplate({ ...BASE_OPTIONS, dataDir: "/tmp/data" });
		const helpMenu = findMenu(template, "Help");
		const dataItem = helpMenu?.submenu?.find((item) => item.label === "Open Data Folder");
		dataItem?.click?.();
		expect(shell.openPath).toHaveBeenCalledWith("/tmp/data");
	});
});

describe("buildAppMenuTemplate — Help menu report-a-problem", () => {
	it("opens a prefilled issue that an outside reporter can submit", async () => {
		const { shell } = await import("electron");
		const template = buildAppMenuTemplate({ ...BASE_OPTIONS, version: "2.0.0", platform: "win32" });
		const helpMenu = findMenu(template, "Help");
		const item = helpMenu?.submenu?.find((m) => m.label === "Report a problem");
		item?.click?.();
		const url = new URL(vi.mocked(shell.openExternal).mock.lastCall?.[0] ?? "");
		expect(url.origin + url.pathname).toBe("https://github.com/idle-builders/hyperidle/issues/new");
		expect(url.searchParams.get("title")).toBe("Bug report");
		expect(url.searchParams.get("body")).toContain("**Version**: 2.0.0\n**OS**: win32");
		expect(url.searchParams.get("body")).toContain("Help → Open Logs Folder");
		expect(url.searchParams.has("labels")).toBe(false);
	});
});
