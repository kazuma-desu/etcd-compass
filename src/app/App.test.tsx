import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

const { loadSavedConnection, loadConnectionHistory } = vi.hoisted(() => ({
	loadSavedConnection: vi.fn().mockResolvedValue(undefined),
	loadConnectionHistory: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@/app/AppShell", () => ({
	AppShell: () => <div data-testid="app-shell" />,
}));

vi.mock("@/features/connections/connection-store", () => ({
	useConnectionStore: () => ({ loadSavedConnection, loadConnectionHistory }),
}));

import App from "./App";

describe("App", () => {
	it("loads the saved connection and history on mount", () => {
		render(<App />);

		expect(screen.getByTestId("app-shell")).toBeInTheDocument();
		expect(loadSavedConnection).toHaveBeenCalledTimes(1);
		expect(loadConnectionHistory).toHaveBeenCalledTimes(1);
	});
});
