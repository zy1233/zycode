// The agent's form questions (`ask_user_question`, ACP elicitation in form mode) and the ACP
// result that the client sends back. The same rules as `crates/zycode-protocol/src/questions.rs`:
// the full questions are in `_meta["pi/questions"]`; the JSON Schema form is the fallback.

export interface FormOption {
  label: string;
  description: string;
}

export interface FormQuestion {
  /** The property name in the form and in the result's `content` (`q1`, `q2`, ...). */
  key: string;
  question: string;
  header: string;
  multiSelect: boolean;
  options: FormOption[];
}

/** The ACP result of a form question. */
export type FormResult =
  | { action: "accept"; content: Record<string, string | string[]> }
  | { action: "decline" }
  | { action: "cancel" };

type Json = Record<string, unknown>;

function obj(value: unknown): Json | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? (value as Json) : undefined;
}

function str(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function schemaKeys(params: Json): string[] {
  const schema = obj(params.requestedSchema);
  const required =
    schema && Array.isArray(schema.required)
      ? (schema.required as unknown[]).filter((k): k is string => typeof k === "string")
      : [];
  if (required.length > 0) return required;
  return Object.keys(obj(schema?.properties) ?? {});
}

/** The questions of an elicitation request's parameters; empty for a request that is not a form. */
export function formQuestions(raw: unknown): FormQuestion[] {
  const params = obj(raw);
  if (!params || (params.mode !== undefined && params.mode !== "form")) return [];
  const keys = schemaKeys(params);
  const meta = obj(params._meta)?.["pi/questions"];
  if (Array.isArray(meta)) {
    const fromMeta: FormQuestion[] = [];
    meta.forEach((item, i) => {
      const q = obj(item);
      if (!q || str(q.question) === "") return;
      const options = Array.isArray(q.options) ? q.options : [];
      fromMeta.push({
        key: keys[i] ?? `q${i + 1}`,
        question: str(q.question),
        header: str(q.header),
        multiSelect: q.multiSelect === true,
        options: options
          .map((o) => ({ label: str(obj(o)?.label), description: str(obj(o)?.description) }))
          .filter((o) => o.label !== ""),
      });
    });
    if (fromMeta.length > 0) return fromMeta;
  }
  const properties = obj(obj(params.requestedSchema)?.properties) ?? {};
  const out: FormQuestion[] = [];
  for (const key of keys) {
    const prop = obj(properties[key]);
    if (!prop) continue;
    const multi = prop.type === "array";
    const items = obj(prop.items);
    const choices = multi ? (items?.anyOf ?? items?.oneOf) : (prop.oneOf ?? prop.anyOf);
    let options: FormOption[] = Array.isArray(choices)
      ? choices
          .map((c) => str(obj(c)?.const))
          .filter((label) => label !== "")
          .map((label) => ({ label, description: "" }))
      : [];
    if (options.length === 0) {
      const plain = multi ? items?.enum : prop.enum;
      if (Array.isArray(plain)) {
        options = plain.filter((v): v is string => typeof v === "string").map((label) => ({ label, description: "" }));
      }
    }
    out.push({ key, question: str(prop.title) || key, header: str(prop.description), multiSelect: multi, options });
  }
  return out;
}

/**
 * The ACP result for the user's answers (by question key, the chosen options and any typed text):
 * a string for a single choice (the first value) and a list for a multiple choice.
 */
export function acceptResult(questions: FormQuestion[], answers: Record<string, string[]>): FormResult {
  const content: Record<string, string | string[]> = {};
  for (const q of questions) {
    const values = (answers[q.key] ?? []).map((v) => v.trim()).filter((v) => v !== "");
    if (q.multiSelect) content[q.key] = values;
    else if (values.length > 0) content[q.key] = values[0]!;
  }
  return { action: "accept", content };
}
