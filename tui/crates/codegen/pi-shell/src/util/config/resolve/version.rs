use semver::Version;
use toml::Value as TomlValue;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VersionKnob {
    Minimum,
    Maximum,
    RequiredMinimum,
    RequiredMaximum,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bound {
    Floor,
    Ceiling,
}

impl VersionKnob {
    pub(crate) fn toml_key(self) -> &'static str {
        match self {
            VersionKnob::Minimum => "minimum_version",
            VersionKnob::Maximum => "maximum_version",
            VersionKnob::RequiredMinimum => "required_minimum_version",
            VersionKnob::RequiredMaximum => "required_maximum_version",
        }
    }

    pub(crate) fn env_var(self) -> &'static str {
        match self {
            VersionKnob::Minimum => "GROK_MINIMUM_VERSION",
            VersionKnob::Maximum => "GROK_MAXIMUM_VERSION",
            VersionKnob::RequiredMinimum => "GROK_REQUIRED_MINIMUM_VERSION",
            VersionKnob::RequiredMaximum => "GROK_REQUIRED_MAXIMUM_VERSION",
        }
    }

    fn bound(self) -> Bound {
        match self {
            VersionKnob::Minimum | VersionKnob::RequiredMinimum => Bound::Floor,
            VersionKnob::Maximum | VersionKnob::RequiredMaximum => Bound::Ceiling,
        }
    }
}

fn cli_version_from_toml(root: &TomlValue, key: &str) -> Option<String> {
    root.get("cli")?.get(key)?.as_str().map(str::to_owned)
}

fn env_version(var: &str) -> Option<String> {
    std::env::var(var).ok()
}

/// `cli.<key>` across the config layers. `managed_only` excludes the user's own
/// `config.toml` so a user-set bound can't count as organization policy.
fn version_candidates(
    layers: &crate::config::ConfigLayers,
    key: &str,
    managed_only: bool,
) -> Vec<String> {
    let crate::config::ConfigLayers {
        system_managed,
        managed,
        user,
        env_overlay: _,
        user_requirements,
        system_requirements,
        mdm_requirements,
        campaigns: _,
    } = layers;
    [
        cli_version_from_toml(system_managed, key),
        cli_version_from_toml(managed, key),
        (!managed_only)
            .then(|| cli_version_from_toml(user, key))
            .flatten(),
        user_requirements
            .as_ref()
            .and_then(|l| cli_version_from_toml(l, key)),
        system_requirements
            .as_ref()
            .and_then(|l| cli_version_from_toml(l, key)),
        mdm_requirements
            .as_ref()
            .and_then(|l| cli_version_from_toml(l, key)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn fold_bound(raws: Vec<String>, knob: VersionKnob) -> Option<Version> {
    let mut best: Option<Version> = None;
    for raw in raws {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        match Version::parse(trimmed) {
            Ok(v) => {
                best = Some(match (best, knob.bound()) {
                    (None, _) => v,
                    (Some(cur), Bound::Floor) => cur.max(v),
                    (Some(cur), Bound::Ceiling) => cur.min(v),
                });
            }
            Err(source) => tracing::warn!(
                knob = knob.toml_key(),
                value = %trimmed,
                error = %source,
                "ignoring invalid version bound"
            ),
        }
    }
    best
}

/// Env joins the same extreme as the layers, so it can only tighten a managed bound.
fn resolve_version_bound<E: Fn(&str) -> Option<String>>(
    layers: &crate::config::ConfigLayers,
    env: &E,
    knob: VersionKnob,
) -> Option<Version> {
    let mut raws = version_candidates(layers, knob.toml_key(), false);
    raws.extend(env(knob.env_var()));
    fold_bound(raws, knob)
}

/// Org-deployed layers only (no `user` layer, no env).
fn resolve_version_bound_managed(
    layers: &crate::config::ConfigLayers,
    knob: VersionKnob,
) -> Option<Version> {
    fold_bound(version_candidates(layers, knob.toml_key(), true), knob)
}

/// The four resolved version bounds: soft `minimum`/`maximum` steer the updater;
/// hard `required_*` gate startup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VersionPolicy {
    pub minimum: Option<Version>,
    pub maximum: Option<Version>,
    pub required_minimum: Option<Version>,
    pub required_maximum: Option<Version>,
}

impl VersionPolicy {
    /// Resolve from config layers and env; every knob fails open.
    pub fn resolve() -> Self {
        let layers = crate::config::ConfigLayers::load().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "version policy: config layers failed to load; using env overrides only");
            crate::config::ConfigLayers::default()
        });
        Self::from_layers(&layers, &env_version)
    }

    fn from_layers<E: Fn(&str) -> Option<String>>(
        layers: &crate::config::ConfigLayers,
        env: &E,
    ) -> Self {
        let get = |knob| resolve_version_bound(layers, env, knob);
        let minimum = get(VersionKnob::Minimum);
        let maximum = get(VersionKnob::Maximum);
        let mut required_minimum = get(VersionKnob::RequiredMinimum);
        let mut required_maximum = get(VersionKnob::RequiredMaximum);

        // A contradictory required range means a user/env bound crossed it. Managed
        // policy is authoritative, so fall back to the managed-only bounds wholesale;
        // a purely managed contradiction still fails open below.
        if let (Some(lo), Some(hi)) = (&required_minimum, &required_maximum)
            && lo > hi
        {
            required_minimum = resolve_version_bound_managed(layers, VersionKnob::RequiredMinimum);
            required_maximum = resolve_version_bound_managed(layers, VersionKnob::RequiredMaximum);
        }

        if let (Some(lo), Some(hi)) = (&minimum, &maximum)
            && lo > hi
        {
            tracing::warn!(%lo, %hi, "minimum_version exceeds maximum_version; updates will be skipped");
        }

        Self {
            minimum,
            maximum,
            required_minimum,
            required_maximum,
        }
    }

    /// An unsatisfiable required range is ignored (fail-open).
    pub fn has_contradictory_required_range(&self) -> bool {
        matches!(
            (&self.required_minimum, &self.required_maximum),
            (Some(lo), Some(hi)) if lo > hi
        )
    }







}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn layers(managed: &str, user: &str, mdm: &str) -> crate::config::ConfigLayers {
        let parse = |s: &str| {
            if s.is_empty() {
                TomlValue::Table(Default::default())
            } else {
                toml::from_str(s).unwrap()
            }
        };
        crate::config::ConfigLayers {
            system_managed: TomlValue::Table(Default::default()),
            managed: parse(managed),
            user: parse(user),
            user_requirements: None,
            system_requirements: None,
            mdm_requirements: if mdm.is_empty() {
                None
            } else {
                Some(parse(mdm))
            },
            ..Default::default()
        }
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn floor_is_semver_max_ceiling_is_semver_min_across_layers() {
        let l = layers(
            "[cli]\nminimum_version = \"0.1.100\"\nmaximum_version = \"0.2.150\"\n",
            "[cli]\nminimum_version = \"0.1.50\"\nmaximum_version = \"0.2.130\"\n",
            "[cli]\nminimum_version = \"0.1.200\"\nmaximum_version = \"0.2.140\"\n",
        );
        let p = VersionPolicy::from_layers(&l, &no_env);
        assert_eq!(p.minimum, Some(v("0.1.200")));
        assert_eq!(p.maximum, Some(v("0.2.130")));
    }

    #[test]
    fn env_tightens_but_cannot_loosen() {
        let l = layers(
            "[cli]\nminimum_version = \"0.2.100\"\nmaximum_version = \"0.2.200\"\n",
            "",
            "",
        );
        let tighten = |var: &str| match var {
            "GROK_MINIMUM_VERSION" => Some("0.2.150".to_string()),
            "GROK_MAXIMUM_VERSION" => Some("0.2.180".to_string()),
            _ => None,
        };
        let p = VersionPolicy::from_layers(&l, &tighten);
        assert_eq!(p.minimum, Some(v("0.2.150")));
        assert_eq!(p.maximum, Some(v("0.2.180")));

        let loosen = |var: &str| match var {
            "GROK_MINIMUM_VERSION" => Some("0.2.1".to_string()),
            "GROK_MAXIMUM_VERSION" => Some("0.2.999".to_string()),
            _ => None,
        };
        let p = VersionPolicy::from_layers(&l, &loosen);
        assert_eq!(p.minimum, Some(v("0.2.100")));
        assert_eq!(p.maximum, Some(v("0.2.200")));
    }

    #[test]
    fn every_knob_fails_open_on_an_invalid_value() {
        let l = layers(
            "[cli]\nminimum_version = \"nope\"\nmaximum_version = \"bad\"\n\
             required_minimum_version = \"junk\"\nrequired_maximum_version = \"0.2.150\"\n",
            "",
            "",
        );
        let p = VersionPolicy::from_layers(&l, &no_env);
        assert_eq!(p.minimum, None);
        assert_eq!(p.maximum, None);
        assert_eq!(p.required_minimum, None);
        assert_eq!(p.required_maximum, Some(v("0.2.150")));
    }

    #[test]
    fn a_user_bound_cannot_cancel_a_managed_hard_bound() {
        // Managed floor; an env ceiling below it would make the range
        // contradictory and naively drop both. The managed floor must survive.
        let l = layers("[cli]\nrequired_minimum_version = \"0.2.100\"\n", "", "");
        let low_ceiling =
            |var: &str| (var == "GROK_REQUIRED_MAXIMUM_VERSION").then(|| "0.2.50".to_string());
        let p = VersionPolicy::from_layers(&l, &low_ceiling);
        assert_eq!(p.required_minimum, Some(v("0.2.100")));
        assert_eq!(p.required_maximum, None);

        // Symmetric: a user floor can't cancel a managed ceiling.
        let l = layers("[cli]\nrequired_maximum_version = \"0.2.100\"\n", "", "");
        let high_floor =
            |var: &str| (var == "GROK_REQUIRED_MINIMUM_VERSION").then(|| "0.2.200".to_string());
        let p = VersionPolicy::from_layers(&l, &high_floor);
        assert_eq!(p.required_maximum, Some(v("0.2.100")));
        assert_eq!(p.required_minimum, None);

        // Tightening BOTH sides into a contradiction must not drop the managed floor.
        let l = layers("[cli]\nrequired_minimum_version = \"0.2.100\"\n", "", "");
        let both = |var: &str| match var {
            "GROK_REQUIRED_MINIMUM_VERSION" => Some("99.0.0".to_string()),
            "GROK_REQUIRED_MAXIMUM_VERSION" => Some("0.0.1".to_string()),
            _ => None,
        };
        let p = VersionPolicy::from_layers(&l, &both);
        assert_eq!(p.required_minimum, Some(v("0.2.100")));
        assert_eq!(p.required_maximum, None);
        assert!(!p.has_contradictory_required_range());

        // A purely managed contradiction still fails open (ignored, not reverted).
        let l = layers(
            "[cli]\nrequired_minimum_version = \"0.3.0\"\nrequired_maximum_version = \"0.2.0\"\n",
            "",
            "",
        );
        let p = VersionPolicy::from_layers(&l, &no_env);
        assert!(p.has_contradictory_required_range());
    }






    #[test]
    fn whitespace_and_empty_values_are_ignored() {
        let l = layers("[cli]\nminimum_version = \"   \"\n", "", "");
        let p = VersionPolicy::from_layers(&l, &no_env);
        assert_eq!(p.minimum, None);
    }
}
