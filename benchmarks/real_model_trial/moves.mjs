// Moves the sliders of a view and looks for the right numbers, computed here from the question.
// A slider is known by its start value (the number in the question).
const ceil = (x) => Math.ceil(x - 1e-9), floor = (x) => Math.floor(x + 1e-9);
// inputs: name -> [start values, value when the view has no such slider (null: it must have one)]
// right: the values -> [[one number in all units that a view may use], ...]; each list must have a number on the screen
export const RULES = {
  V01: { inputs: { rps: [[500], null], ms: [[80], 80] }, right: ({ rps, ms }) => [[ceil((rps * ms) / 1000)]] },
  V03: { inputs: { req: [[12], null], gb: [[300], null] }, right: ({ req, gb }) => [[req * 0.4 + gb * 0.09]] },
  V04: { inputs: { n: [[2000], null], days: [[30], 30] }, right: ({ n, days }) => [[n * days * 0.00177]] },
  V05: {
    inputs: { rate: [[1200], 1200], size: [[350], 350], days: [[30], null] },
    right: ({ rate, size, days }) => { const b = rate * size * 86400 * days; return [[b / 1e9, b / 1e12, b / 2 ** 30, b / 2 ** 40]]; },
  },
  V06: { inputs: { n: [[8], null], pool: [[20], 20], all: [[200], 200], keep: [[10], 10] }, right: ({ n, all, keep }) => [[floor((all - keep) / n)]] },
  V07: { inputs: { n: [[3, 5], null] }, right: ({ n }) => [[floor(n / 2) + 1], [n - floor(n / 2) - 1]] },
  V08: { inputs: { days: [[30], null] }, right: ({ days }) => [0.001, 0.0005, 0.0001].map((x) => [days * 1440 * x, days * 24 * x, days * 86400 * x]) },
  V09: {
    inputs: { batch: [[100, 500], null], items: [[10000], 10000] },
    right: ({ batch, items }) => { const ms = ceil(items / batch) * 120 + 2 * items; return [[ms, ms / 1000]]; }, // the last call is not full
  },
  V10: { inputs: { start: [[200], null], n: [[5], null] }, right: ({ start, n }) => { const ms = start * (2 ** n - 1); return [[ms, ms / 1000]]; } },
  V12: { inputs: { n: [[], null] }, right: ({ n }) => [[n * 0.0008]] },
};

const flat = (nodes, out = []) => { for (const n of nodes) { out.push(n); flat(n.children ?? [], out); } return out; };
const sliders = (view) => flat(view.nodes).filter((n) => n.type === "Slider" && n.props.onChange);

/** The numbers on the screen, without the slider lines, each with the step of its last digit. */
function shown(snapshot) {
  const text = snapshot.split("\n").filter((l) => !/: \S+ \(\S+ to \S+\)$/.test(l)).join("\n");
  return [...text.matchAll(/(?<![\w.])(\d[\d,]*)(\.\d+)?\s*(万)?/g)].map(([, whole, part = "", wan]) => {
    const unit = wan ? 10000 : 1;
    return [Number(whole.replaceAll(",", "") + part) * unit, 10 ** -Math.max(0, part.length - 1) * unit];
  });
}

/** Some values of a slider: both ends, the start, and steps in between that no round number favours. */
function stops({ min = 0, max = 100, step = 1, value }) {
  const n = Math.floor((max - min) / step + 1e-9), at = new Set([0, 1, n]);
  for (const f of [0.03, 0.07, 0.13, 0.24, 0.37, 0.52, 0.68, 0.81, 0.93]) at.add(Math.round(f * n));
  return [...new Set([value, ...[...at].filter((i) => i >= 0 && i <= n).map((i) => Number((min + i * step).toPrecision(12)))])];
}

/** {tried, wrong, example} of a view. null: it has no slider. `tried: 0`: a slider that is not in RULES, so a person must look.
 *  `open` gives a new runtime and its first view. */
export function move(question, open) {
  const rule = RULES[question], unknown = { tried: 0, wrong: 0, example: null };
  const first = sliders(open().view);
  if (!first.length) return null;
  if (!rule) return unknown;
  const names = Object.keys(rule.inputs), of = new Map();
  for (const [i, s] of first.entries()) {
    const fit = names.filter((n) => ![...of.values()].includes(n) && rule.inputs[n][0].includes(s.props.value));
    const name = fit.length === 1 ? fit[0] : first.length === 1 && names.length === 1 ? names[0] : null;
    if (!name) return unknown;
    of.set(i, name);
  }
  if (names.some((n) => rule.inputs[n][1] === null && ![...of.values()].includes(n))) return unknown;
  // One slider after the other, then all of them together at the same place of their scale.
  const all = first.map((s) => stops(s.props)), places = [];
  first.forEach((_, i) => all[i].forEach((x) => places.push(first.map((s, j) => (j === i ? x : s.props.value)))));
  for (let k = 0; k < Math.max(...all.map((a) => a.length)); k++) for (let d = 0; d < 3; d++) places.push(all.map((a, j) => a[(k + d * j) % a.length]));
  const states = [...new Set(places.map((p) => JSON.stringify(p)))].map((p) => JSON.parse(p));
  let wrong = 0, example = null;
  for (const state of states) {
    const { runtime, view } = open();
    let now = view;
    state.forEach((x, i) => { now = runtime.dispatch(sliders(now)[i].props.onChange, x); });
    const values = Object.fromEntries(names.map((n) => [n, rule.inputs[n][1]]));
    sliders(now).forEach((s, i) => { values[of.get(i)] = s.props.value; });
    const numbers = shown(runtime.snapshot());
    const missing = rule.right(values).filter((units) => !units.some((want) => numbers.some(([x, digit]) => Math.abs(x - want) <= 0.5001 * digit + 1e-9)));
    if (missing.length) { wrong++; example ??= `${JSON.stringify(values)}: ${Number(missing[0][0].toFixed(3))} is not on the screen`; }
  }
  return { tried: states.length, wrong, example };
}
