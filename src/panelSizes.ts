import { PANEL_NAMES } from "./panelDock";
import type { PanelName } from "./store";

export interface DockSizes {
  left: number;
  right: number;
  bottom: number;
}

export type PanelWeights = Partial<Record<PanelName, number>>;

export const DEFAULT_DOCK_SIZES: DockSizes = { left: 220, right: 220, bottom: 160 };

const DOCK_SIZES_KEY = "edgeterm.dockSizes";
const PANEL_WEIGHTS_KEY = "edgeterm.panelWeights";

const MIN_SIZE = 80;
const MAX_SIZE = 720;

const isNumber = (value: unknown): value is number =>
  typeof value === "number" && Number.isFinite(value);

const size = (value: unknown, fallback: number) =>
  isNumber(value) ? Math.min(Math.max(value, MIN_SIZE), MAX_SIZE) : fallback;

export const parseDockSizes = (raw: unknown): DockSizes => {
  const value = (typeof raw === "object" && raw !== null ? raw : {}) as Record<
    string,
    unknown
  >;
  return {
    left: size(value.left, DEFAULT_DOCK_SIZES.left),
    right: size(value.right, DEFAULT_DOCK_SIZES.right),
    bottom: size(value.bottom, DEFAULT_DOCK_SIZES.bottom),
  };
};

export const parsePanelWeights = (raw: unknown): PanelWeights => {
  const weights: PanelWeights = {};
  if (typeof raw !== "object" || raw === null) return weights;
  const value = raw as Record<string, unknown>;
  for (const panel of PANEL_NAMES) {
    const weight = value[panel];
    if (isNumber(weight) && weight > 0) weights[panel] = weight;
  }
  return weights;
};

const read = (key: string): unknown => {
  try {
    const stored = localStorage.getItem(key);
    return stored ? JSON.parse(stored) : undefined;
  } catch {
    return undefined;
  }
};

const write = (key: string, value: unknown) => {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // The sizes still apply for this run when storage is unavailable.
  }
};

export const loadDockSizes = (): DockSizes => parseDockSizes(read(DOCK_SIZES_KEY));
export const saveDockSizes = (sizes: DockSizes) => write(DOCK_SIZES_KEY, sizes);

export const loadPanelWeights = (): PanelWeights =>
  parsePanelWeights(read(PANEL_WEIGHTS_KEY));
export const savePanelWeights = (weights: PanelWeights) =>
  write(PANEL_WEIGHTS_KEY, weights);
