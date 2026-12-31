import { mount } from "nsh";
import { device } from "./src/device";
import { Phone } from "./src/Phone";

mount(() => <Phone backend={device} />);
