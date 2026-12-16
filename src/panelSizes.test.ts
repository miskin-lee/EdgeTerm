import { describe, expect, it } from "vitest";

import {
  DEFAULT_DOCK_SIZES,
  parseDockSizes,
  parsePanelWeights,
} from "./panelSizes";

describe("parseDockSizes", () => {
  it("keeps valid sizes and clamps them to the splitter bounds", () => {
    expect(parseDockSizes({ left: 300, right: 5000, bottom: 10 })).toEqual({
      left: 300,
      right: 720,
      bottom: 80,
    });
  });

  it("falls back to the defaults for missing or malformed values", () => {
    expect(parseDockSizes(null)).toEqual(DEFAULT_DOCK_SIZES);
    expect(parseDockSizes({ left: "wide", right: NaN })).toEqual(
      DEFAULT_DOCK_SIZES,
    );
  });
});

describe("parsePanelWeights", () => {
  it("keeps only positive weights of known panels", () => {
    expect(
      parsePanelWeights({ sessions: 1.5, filer: -1, sender: "x", other: 2 }),
    ).toEqual({ sessions: 1.5 });
    expect(parsePanelWeights(undefined)).toEqual({});
  });
});
