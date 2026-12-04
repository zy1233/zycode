// The fonts of the app: Inter for text and OpenMono for code, both under the SIL Open Font
// License 1.1 (assets/fonts/*-OFL.txt). Inter comes from rsms/inter 4.1, OpenMono from
// anomalyco/openmono 1.001 (https://openmono.com), the monospace font of OpenCode.
//
// An import registers the font before the first frame and gives its family name. nsh.json's
// theme names these families in `font-sans` and `font-mono`, which the text and the code
// components use. Only the four faces whose family name is the plain family are shipped
// (Regular, Italic, Bold, Bold Italic): a weight between them takes the nearest face.
import interBold from "../../assets/fonts/Inter-Bold.woff2";
import interBoldItalic from "../../assets/fonts/Inter-BoldItalic.woff2";
import interItalic from "../../assets/fonts/Inter-Italic.woff2";
import interRegular from "../../assets/fonts/Inter-Regular.woff2";
import openMonoBold from "../../assets/fonts/OpenMono-Bold.woff2";
import openMonoBoldItalic from "../../assets/fonts/OpenMono-BoldItalic.woff2";
import openMonoItalic from "../../assets/fonts/OpenMono-Italic.woff2";
import openMonoRegular from "../../assets/fonts/OpenMono-Regular.woff2";

/** The family names the imports registered, text faces first. */
export const APP_FONT_FAMILIES = {
  sans: [interRegular, interItalic, interBold, interBoldItalic],
  mono: [openMonoRegular, openMonoItalic, openMonoBold, openMonoBoldItalic],
} as const;
