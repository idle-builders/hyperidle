import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";
import { FolderSection } from "./People";

const noop = () => {};
const noopRemove = (_name: string) => {};

it("shows the desktop-only message when the folders API is unavailable", () => {
	const html = renderToStaticMarkup(
		createElement(FolderSection, {
			hasFolders: false,
			folderEntries: [],
			folderProblem: null,
			mine: true,
			onAdd: noop,
			onRemove: noopRemove,
		}),
	);
	expect(html).toContain("Folder linking requires the HyperIdle desktop app.");
});

it("shows Add a folder button when the folders API is available and viewer is owner", () => {
	const html = renderToStaticMarkup(
		createElement(FolderSection, {
			hasFolders: true,
			folderEntries: [],
			folderProblem: null,
			mine: true,
			onAdd: noop,
			onRemove: noopRemove,
		}),
	);
	expect(html).toContain("Add a folder");
	expect(html).toContain("No folders linked yet.");
});

it("shows linked folder names and Remove buttons when folders are present", () => {
	const html = renderToStaticMarkup(
		createElement(FolderSection, {
			hasFolders: true,
			folderEntries: [
				{ name: "my-repo", path: "/home/user/my-repo", isGit: true, isMissing: false },
			],
			folderProblem: null,
			mine: true,
			onAdd: noop,
			onRemove: noopRemove,
		}),
	);
	expect(html).toContain("my-repo");
	expect(html).toContain("Remove");
});

it("hides Add and Remove when viewer is not owner", () => {
	const html = renderToStaticMarkup(
		createElement(FolderSection, {
			hasFolders: true,
			folderEntries: [
				{ name: "their-repo", path: "/home/user/their-repo", isGit: false, isMissing: false },
			],
			folderProblem: null,
			mine: false,
			onAdd: noop,
			onRemove: noopRemove,
		}),
	);
	expect(html).toContain("their-repo");
	expect(html).not.toContain("Remove");
	expect(html).not.toContain("Add a folder");
});
