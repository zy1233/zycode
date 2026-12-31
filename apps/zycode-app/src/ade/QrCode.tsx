// The QR code that the daemon makes of a pairing link (`PairStartResponse.qr`): a text for each row,
// `1` for a dark square.

import { Canvas } from "nsh";
import type { CanvasRenderingContext2D } from "nsh";

/** The side of a square in points. */
const SQUARE = 4;
/** The light border that the standard asks for, in squares. */
const BORDER = 4;

export const qrSide = (rows: string[]) => (rows.length + 2 * BORDER) * SQUARE;

/** Black on white in each theme: a camera may not read the reverse. */
export function drawQr(
  cx: Pick<CanvasRenderingContext2D, "fillStyle" | "fillRect">,
  rows: string[],
) {
  const side = qrSide(rows);
  cx.fillStyle = "#ffffff";
  cx.fillRect(0, 0, side, side);
  cx.fillStyle = "#000000";
  rows.forEach((row, y) => {
    for (const run of row.matchAll(/1+/g)) {
      const x = (run.index + BORDER) * SQUARE;
      cx.fillRect(x, (y + BORDER) * SQUARE, run[0].length * SQUARE, SQUARE);
    }
  });
}

export function QrCode(props: { rows: string[]; label: string; testID?: string }) {
  return (
    <Canvas
      testID={props.testID}
      accessibilityLabel={props.label}
      style={{ width: qrSide(props.rows), height: qrSide(props.rows) }}
      draw={(cx) => drawQr(cx, props.rows)}
    />
  );
}
