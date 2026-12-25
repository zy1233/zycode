// The fonts of the app: Inter for text and OpenMono for code, both under the SIL Open Font
// License 1.1 (assets/fonts/*-OFL.txt). Inter comes from rsms/inter 4.1, OpenMono from
// anomalyco/openmono 1.001 (https://openmono.com), the monospace font of OpenCode.
//
// An import registers the font before the first frame and gives its family name. nsh.json's
// theme names these families in `font-sans` and `font-mono`, which the text and the code
// components use. A weight with no face takes the nearest one, and nothing says so: `font-medium`
// drew as Regular and `font-semibold` as Bold until Inter Medium (500) and SemiBold (600) came. Both
// register as "Inter": NSH reads the typographic family (name 16) before the family (name 1), which
// is "Inter Medium" in these files. There is no Medium or SemiBold italic, and OpenMono has only
// Regular and Bold.
import interBold from "../../assets/fonts/Inter-Bold.woff2";
import interBoldItalic from "../../assets/fonts/Inter-BoldItalic.woff2";
import interItalic from "../../assets/fonts/Inter-Italic.woff2";
import interMedium from "../../assets/fonts/Inter-Medium.woff2";
import interRegular from "../../assets/fonts/Inter-Regular.woff2";
import interSemiBold from "../../assets/fonts/Inter-SemiBold.woff2";
import openMonoBold from "../../assets/fonts/OpenMono-Bold.woff2";
import openMonoBoldItalic from "../../assets/fonts/OpenMono-BoldItalic.woff2";
import openMonoItalic from "../../assets/fonts/OpenMono-Italic.woff2";
import openMonoRegular from "../../assets/fonts/OpenMono-Regular.woff2";

/** The family names the imports registered, text faces first. */
export const APP_FONT_FAMILIES = {
  sans: [interRegular, interItalic, interMedium, interSemiBold, interBold, interBoldItalic],
  mono: [openMonoRegular, openMonoItalic, openMonoBold, openMonoBoldItalic],
} as const;
