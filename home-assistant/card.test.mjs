// node --test home-assistant/
import assert from "node:assert/strict";
import { test } from "node:test";
import { holdEnd, reason, related, stepped } from "./heatbus-thermostat-card.js";

const hass = {
  entities: {
    "climate.bath": { device_id: "a" },
    "climate.hall": { device_id: "b" },
    "number.hall_x": { device_id: "b" },
    "sensor.bath_temperature": { device_id: "a" },
    "sensor.bath_until": { device_id: "a" },
    "number.bath_x": { device_id: "a" },
    "button.bath_end": { device_id: "a" },
  },
  states: {
    "sensor.bath_temperature": { attributes: { device_class: "temperature" } },
    "sensor.bath_until": { attributes: { device_class: "timestamp" } },
  },
};

test("a zone's entities are its device's, unless the card names them", () => {
  assert.deepEqual(related(hass, { entity: "climate.bath" }), {
    normal: "number.bath_x",
    holdUntil: "sensor.bath_until",
    endHold: "button.bath_end",
  });
  assert.equal(related(hass, { entity: "climate.hall" }).endHold, undefined);
  assert.equal(related(hass, { entity: "climate.bath", normal: "number.other" }).normal, "number.other");
  assert.equal(related({ states: {} }, { entity: "climate.gone" }).normal, undefined);
});

test("a step goes to the next half degree, within the limits", () => {
  assert.equal(stepped(21, 1, 5, 30), 21.5);
  assert.equal(stepped(21, -1, 5, 30), 20.5);
  assert.equal(stepped(21.3, 1, 5, 30), 21.5);
  assert.equal(stepped(21.3, -1, 5, 30), 21);
  assert.equal(stepped(30, 1, 5, 30), 30);
  assert.equal(stepped(5, -1, 5, 30), 5);
});

test("a hold's end shows its day only where it is not today, and nothing once it passed", () => {
  const now = new Date(2026, 11, 17, 12, 0);
  assert.equal(holdEnd(new Date(2026, 11, 17, 14, 30).toISOString(), now, "en-GB"), "14:30");
  assert.match(holdEnd(new Date(2026, 11, 18, 6, 0).toISOString(), now, "en-GB"), /Fri.*06:00/);
  for (const none of ["unknown", "unavailable", undefined, null, new Date(2026, 11, 17, 11, 0).toISOString()]) {
    assert.equal(holdEnd(none, now, "en-GB"), null);
  }
});

test("the caption goes by what is reported: a hold, the normal temperature, or the week", () => {
  assert.equal(reason(true, 23, 21), "held");
  assert.equal(reason(false, 21, 21), "the normal temperature");
  assert.equal(reason(false, 18.5, 21), "by its week");
  // No normal temperature's entity, or no state yet.
  assert.equal(reason(false, 21, null), "");
  assert.equal(reason(false, null, 21), "");
});
