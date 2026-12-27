# The heatbus thermostat card

A dashboard card for Home Assistant that shows one zone: the room's temperature and humidity, the temperature that applies **now**, the zone's **normal** temperature, and the hold running, with a button that ends it.

| On the card | What it does |
| --- | --- |
| **Now**, − and + | Sets what applies now. During a hold it changes the hold's temperature and keeps its end; without one it changes, for good, the temperature of the level that applies in this half hour of the week, as the ring at the wall does and as Home Assistant's own thermostat does. |
| **Normal**, − and + | Sets the zone's normal temperature, the first of its week's levels, also while a hold runs. |
| **End hold** | Ends the hold. The row shows only while one runs. |

The card only uses the entities the root announces over MQTT, so without it everything still works from Home Assistant's own cards: the thermostat, "Normal temperature", "Hold until" and "End hold".

## Install

1. Copy `heatbus-thermostat-card.js` into the `www` folder beside Home Assistant's `configuration.yaml`. If you had to create `www`, restart Home Assistant.
2. In **Settings → Dashboards**, open **Resources** from the menu at the top right (it shows only with **Advanced mode** on in your profile). Add `/local/heatbus-thermostat-card.js?v=1` as a **JavaScript module**.
3. Reload the browser page. Edit a dashboard, add a card, and pick **heatbus thermostat**; or in YAML:

```yaml
type: custom:heatbus-thermostat-card
entity: climate.living_room
```

After copying a newer version, change `v=1` to `v=2` in the resource, so that browsers do not keep the old one.

The zone's other entities are found by themselves, through its device. Where that fails, name them with `normal`, `hold_until` and `end_hold`; `name` replaces the zone's name.

Home Assistant's broker user must be allowed to write `heatbus/zone/+/+/set`, and `heatbus/away/set` to begin and end Away. Mosquitto drops a message its ACL forbids without saying so.

## Test

`node --test` in this folder runs the card's own tests; nothing needs installing.
