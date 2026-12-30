// The app: which page is on the screen.
import { keyboardFrame, signal, UrlScheme, View } from "nsh";
import { t } from "nsh/i18n";
import { BackHandler } from "nsh/mobile";
import type { Backend } from "./backend";
import { ComputerPage } from "./ComputerPage";
import { ComputersPage } from "./ComputersPage";
import { PairPage } from "./PairPage";
import { RehearsalPage } from "./RehearsalPage";
import { SessionPage } from "./SessionPage";

type Place =
  | { at: "computer"; computer: string }
  | { at: "session"; computer: string; session: string; title: string }
  | { at: "rehearsal" };

export function Phone(props: { backend: Backend }) {
  const backend = props.backend;
  /** The pages over the list of the computers. */
  const places = signal<Place[]>([]);
  /** A pairing link that waits for the word of the user. It can come from any page of the web. */
  const link = signal<string | null>(null);

  const open = (place: Place) => places.update((over) => [...over, place]);
  const back = () => {
    if (link() !== null) {
      link.set(null);
      return true;
    }
    if (places().length === 0) return false;
    places.update((over) => over.slice(0, -1));
    return true;
  };
  BackHandler.on("press", back);
  // The link that started the app comes here too.
  UrlScheme.on("open", ({ url }) => link.set(url));

  const page = () => {
    const offered = link();
    if (offered !== null) {
      return (
        <PairPage
          backend={backend}
          link={offered}
          back={back}
          paired={(computer) => {
            link.set(null);
            places.set([{ at: "computer", computer }]);
          }}
        />
      );
    }
    const place = places().at(-1);
    switch (place?.at) {
      case "computer":
        return (
          <ComputerPage
            backend={backend}
            computer={place.computer}
            back={back}
            open={(session, title) =>
              open({ at: "session", computer: place.computer, session, title })
            }
          />
        );
      case "session":
        return (
          <SessionPage
            watch={backend.watch(place.computer, place.session)}
            title={place.title || t("sessions.untitled")}
            back={back}
          />
        );
      case "rehearsal":
        return <RehearsalPage backend={backend} back={back} />;
      default:
        return (
          <ComputersPage
            backend={backend}
            open={(computer) => open({ at: "computer", computer })}
            offer={(offered) => link.set(offered)}
            rehearse={() => open({ at: "rehearsal" })}
          />
        );
    }
  };

  return (
    <View
      class="flex-1 bg-background"
      style={{
        paddingTop: "env(safe-area-inset-top)",
        // The keyboard covers the bar of the system, and its height includes the bar.
        paddingBottom:
          keyboardFrame().height > 0
            ? "env(keyboard-inset-height)"
            : "env(safe-area-inset-bottom)",
      }}
    >
      {page()}
    </View>
  );
}
