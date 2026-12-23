// The agent's form questions (`ask_user_question`, ACP `session/elicitation`) as the daemon
// passes them on (`question_requested`), and the ACP result that the app sends back with
// `zycode/question/respond`. The same rules as `crates/zycode-protocol/src/questions.rs`:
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

/** One question's answer: the chosen options and the text that the user typed. */
export interface FormAnswer {
  picked: string[];
  other: string;
}

type Json = Record<string, unknown>;

function obj(value: unknown): Json | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Json)
    : null;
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

/** The questions of an elicitation request's parameters. */
export function formQuestions(raw: unknown): FormQuestion[] {
  const params = obj(raw);
  if (!params) return [];
  const keys = schemaKeys(params);
  const meta = obj(params._meta)?.["pi/questions"];
  if (Array.isArray(meta)) {
    const fromMeta = meta
      .map((item, i): FormQuestion | null => {
        const q = obj(item);
        if (!q || !str(q.question)) return null;
        const options = Array.isArray(q.options) ? q.options : [];
        return {
          key: keys[i] ?? `q${i + 1}`,
          question: str(q.question),
          header: str(q.header),
          multiSelect: q.multiSelect === true,
          options: options
            .map((o) => ({ label: str(obj(o)?.label), description: str(obj(o)?.description) }))
            .filter((o) => o.label !== ""),
        };
      })
      .filter((q): q is FormQuestion => q !== null);
    if (fromMeta.length > 0) return fromMeta;
  }
  const properties = obj(obj(params.requestedSchema)?.properties) ?? {};
  return keys
    .map((key): FormQuestion | null => {
      const prop = obj(properties[key]);
      if (!prop) return null;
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
          options = plain
            .filter((v): v is string => typeof v === "string")
            .map((label) => ({ label, description: "" }));
        }
      }
      return {
        key,
        question: str(prop.title) || key,
        header: str(prop.description),
        multiSelect: multi,
        options,
      };
    })
    .filter((q): q is FormQuestion => q !== null);
}

/** The values of one answer: the chosen options, then the typed text when there is one. */
export function answerValues(answer: FormAnswer | undefined): string[] {
  if (!answer) return [];
  const values = [...answer.picked];
  if (answer.other.trim() !== "") values.push(answer.other.trim());
  return values;
}

/** Whether every question has an answer, so the app can send them. */
export function allAnswered(questions: FormQuestion[], answers: Record<string, FormAnswer>): boolean {
  return questions.every((q) => answerValues(answers[q.key]).length > 0);
}

/**
 * The ACP result for the answers: `accept` with a string for a single choice (the typed text
 * takes the place of the option) and a list for a multiple choice.
 */
export function acceptResult(
  questions: FormQuestion[],
  answers: Record<string, FormAnswer>,
): { action: "accept"; content: Record<string, string | string[]> } {
  const content: Record<string, string | string[]> = {};
  for (const q of questions) {
    const answer = answers[q.key];
    if (q.multiSelect) {
      content[q.key] = answerValues(answer);
    } else {
      const typed = answer?.other.trim() ?? "";
      const value = typed !== "" ? typed : (answer?.picked[0] ?? "");
      if (value !== "") content[q.key] = value;
    }
  }
  return { action: "accept", content };
}

/** Pick or unpick an option: one for a single choice (the typed text goes), many otherwise. */
export function toggleOption(question: FormQuestion, answer: FormAnswer | undefined, label: string): FormAnswer {
  const current = answer ?? { picked: [], other: "" };
  if (question.multiSelect) {
    const picked = current.picked.includes(label)
      ? current.picked.filter((p) => p !== label)
      : [...current.picked, label];
    return { ...current, picked };
  }
  return { picked: current.picked[0] === label ? [] : [label], other: "" };
}

/** Type the user's own answer: for a single choice, it takes the place of the option. */
export function typeOther(question: FormQuestion, answer: FormAnswer | undefined, text: string): FormAnswer {
  const current = answer ?? { picked: [], other: "" };
  return question.multiSelect ? { ...current, other: text } : { picked: [], other: text };
}
