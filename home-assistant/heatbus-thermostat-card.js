// A thermostat for a heatbus zone, as a Home Assistant dashboard card: the
// temperature that applies now and the zone's normal one, each with its own
// buttons, and the hold running, with a button that ends it.
//
// It only shows and calls the entities the root announces over MQTT
// (crates/node/src/mqtt/publish.rs), so without it they still do everything.
// No dependencies. Installing it: README.md beside this file.

const STEP = 0.5;
/** How long after the last press a new value is sent, ms: several presses go as one. */
const SEND_AFTER_MS = 700;
/** How long a value sent is shown while Home Assistant still reports the old one, ms. */
const SHOW_SENT_MS = 15_000;

/** The zone's other entities: those of the climate entity's device, unless `config` names them. */
export function related(hass, config) {
  const device = hass.entities?.[config.entity]?.device_id;
  const ids = device ? Object.keys(hass.entities).filter((id) => hass.entities[id].device_id === device) : [];
  const first = (test) => ids.find((id) => test(id, hass.states[id]));
  return {
    normal: config.normal ?? first((id) => id.startsWith("number.")),
    holdUntil:
      config.hold_until ??
      first((id, state) => id.startsWith("sensor.") && state?.attributes.device_class === "timestamp"),
    endHold: config.end_hold ?? first((id) => id.startsWith("button.")),
  };
}

/** `value` one step up or down, on the half degree and within the limits. */
export function stepped(value, direction, min, max) {
  const on = value / STEP;
  const next = direction > 0 ? Math.floor(on + 1e-6) + 1 : Math.ceil(on - 1e-6) - 1;
  return Math.min(max, Math.max(min, next * STEP));
}

/** When the hold ends, in words: the time, with the day where it is not today; null while none runs. */
export function holdEnd(state, now, language) {
  const end = new Date(state ?? NaN);
  if (Number.isNaN(end.getTime()) || end <= now) return null;
  const time = { hour: "2-digit", minute: "2-digit" };
  const today = end.toDateString() === now.toDateString();
  return end.toLocaleString(language, today ? time : { weekday: "short", ...time });
}

const number = (value) => {
  const n = Number.parseFloat(value);
  return Number.isFinite(n) ? n : null;
};

const STYLE = `
  ha-card { padding: 16px; display: grid; gap: 12px; }
  .head { display: flex; justify-content: space-between; align-items: baseline; gap: 12px; }
  .name { font-size: 1.15em; font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .room { color: var(--secondary-text-color); white-space: nowrap; }
  .row { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
  .label { display: grid; }
  .label small { color: var(--secondary-text-color); }
  .set { display: flex; align-items: center; gap: 8px; }
  .value { min-width: 4.2em; text-align: center; font-variant-numeric: tabular-nums; }
  .now .value { font-size: 1.8em; min-width: 3.2em; }
  .heating .now .value { color: var(--state-climate-heat-color, #ff8100); }
  button { font: inherit; color: inherit; cursor: pointer; border-radius: 999px;
    border: 1px solid var(--divider-color); background: none; min-height: 40px; }
  .set button { width: 40px; font-size: 1.2em; line-height: 1; }
  .text { padding: 0 16px; }
  button:hover:enabled { background: var(--secondary-background-color); }
  button:focus-visible { outline: 2px solid var(--primary-color); outline-offset: 2px; }
  button:disabled { opacity: 0.4; cursor: default; }
  button[aria-pressed="true"] { background: var(--primary-color); color: var(--text-primary-color); }
  .modes { display: flex; gap: 8px; }
  .modes button { flex: 1; }
  [hidden] { display: none !important; }
`;

const BODY = `
  <ha-card>
    <div class="head"><span class="name"></span><span class="room"></span></div>
    <div class="row now"><span class="label"><span>Now</span><small class="why"></small></span>
      <span class="set"><button data-set="now" data-step="-1" aria-label="Now: cooler">−</button>
      <span class="value" aria-live="polite"></span>
      <button data-set="now" data-step="1" aria-label="Now: warmer">+</button></span></div>
    <div class="row hold"><span class="until"></span><button class="text end">End hold</button></div>
    <div class="row normal"><span class="label"><span>Normal</span><small>without a hold or a schedule</small></span>
      <span class="set"><button data-set="normal" data-step="-1" aria-label="Normal: cooler">−</button>
      <span class="value" aria-live="polite"></span>
      <button data-set="normal" data-step="1" aria-label="Normal: warmer">+</button></span></div>
    <div class="modes"><button data-mode="auto">Schedule</button><button data-mode="heat">Manual</button></div>
  </ha-card>
`;

class HeatbusThermostatCard extends (globalThis.HTMLElement ?? class {}) {
  #config;
  #hass;
  /** What was set here and not reported back yet, by "now" and "normal". */
  #set = {};

  setConfig(config) {
    if (!config.entity?.startsWith("climate.")) throw new Error("entity: a heatbus zone's climate entity");
    this.#config = config;
    if (this.#hass) this.#render();
  }

  set hass(hass) {
    this.#hass = hass;
    if (this.#config) this.#render();
  }

  getCardSize() {
    return 4;
  }

  getGridOptions() {
    return { columns: 6, min_columns: 6 };
  }

  static getStubConfig(hass) {
    const climates = Object.keys(hass.states).filter((id) => id.startsWith("climate."));
    return { entity: climates.find((id) => related(hass, { entity: id }).endHold) ?? climates[0] ?? "climate.zone" };
  }

  static getConfigForm() {
    return { schema: [{ name: "entity", required: true, selector: { entity: { domain: "climate" } } }, { name: "name", selector: { text: {} } }] };
  }

  disconnectedCallback() {
    // What was pressed just before leaving the page is still sent.
    for (const which of Object.keys(this.#set)) if (this.#set[which].timer) this.#send(which);
  }

  #build() {
    const root = this.attachShadow({ mode: "open" });
    root.innerHTML = `<style>${STYLE}</style>${BODY}`;
    root.addEventListener("click", (event) => {
      const button = event.target.closest("button");
      if (!button) return;
      const { set, step, mode } = button.dataset;
      if (set) this.#step(set, Number(step));
      else if (mode) this.#hass.callService("climate", "set_hvac_mode", { entity_id: this.#config.entity, hvac_mode: mode });
      else this.#endHold();
    });
  }

  /** Entity, its value and limits, and the service that sets it. */
  #target(which) {
    const climate = this.#hass.states[this.#config.entity];
    if (which === "now") {
      const a = climate?.attributes ?? {};
      return { id: this.#config.entity, value: number(a.temperature), min: a.min_temp ?? 5, max: a.max_temp ?? 30, call: ["climate", "set_temperature", "temperature"] };
    }
    const id = related(this.#hass, this.#config).normal;
    const state = this.#hass.states[id];
    return { id, value: number(state?.state), min: state?.attributes.min ?? 5, max: state?.attributes.max ?? 30, call: ["number", "set_value", "value"] };
  }

  /** The value to show: what was just set here, until Home Assistant reports it. */
  #shown(which) {
    const { value } = this.#target(which);
    const set = this.#set[which];
    if (set && !set.timer && (set.value === value || Date.now() > set.until)) delete this.#set[which];
    return this.#set[which]?.value ?? value;
  }

  #step(which, direction) {
    const shown = this.#shown(which);
    if (shown === null) return;
    const { min, max } = this.#target(which);
    clearTimeout(this.#set[which]?.timer);
    const timer = setTimeout(() => this.#send(which), SEND_AFTER_MS);
    this.#set[which] = { value: stepped(shown, direction, min, max), timer };
    this.#render();
  }

  #send(which) {
    const set = this.#set[which];
    clearTimeout(set.timer);
    set.timer = undefined;
    set.until = Date.now() + SHOW_SENT_MS;
    const { id, call } = this.#target(which);
    const [domain, service, field] = call;
    Promise.resolve(this.#hass.callService(domain, service, { entity_id: id, [field]: set.value })).catch(() => {
      delete this.#set[which];
      this.#render();
    });
    setTimeout(() => this.#render(), SHOW_SENT_MS + 100);
  }

  #endHold() {
    clearTimeout(this.#set.now?.timer);
    delete this.#set.now;
    this.#hass.callService("button", "press", { entity_id: related(this.#hass, this.#config).endHold });
    this.#render();
  }

  #render() {
    if (!this.shadowRoot) this.#build();
    const hass = this.#hass;
    const $ = (selector) => this.shadowRoot.querySelector(selector);
    const climate = hass.states[this.#config.entity];
    const there = Boolean(climate) && !["unavailable", "unknown"].includes(climate.state);
    const a = climate?.attributes ?? {};
    const language = hass.locale?.language;
    const degrees = (value) =>
      value === null ? "–" : `${value.toLocaleString(language, { minimumFractionDigits: 1, maximumFractionDigits: 1 })} °C`;
    const ids = related(hass, this.#config);
    const until = there ? holdEnd(hass.states[ids.holdUntil]?.state, new Date(), language) : null;

    $(".name").textContent = this.#config.name ?? a.friendly_name ?? this.#config.entity;
    const humidity = number(a.current_humidity);
    const room = number(a.current_temperature);
    $(".room").textContent = !there
      ? climate ? "no connection" : "no such entity"
      : [room === null ? null : degrees(room), humidity === null ? null : `${Math.round(humidity)} %`].filter(Boolean).join(" · ");
    $("ha-card").classList.toggle("heating", there && a.hvac_action === "heating");
    $(".why").textContent = !there ? "" : until ? "held" : climate.state === "auto" ? "by the schedule" : "the normal temperature";
    for (const which of ["now", "normal"]) {
      const value = this.#shown(which);
      $(`.${which} .value`).textContent = there ? degrees(value) : "–";
      const { min, max } = this.#target(which);
      for (const button of this.shadowRoot.querySelectorAll(`[data-set="${which}"]`)) {
        const end = Number(button.dataset.step) > 0 ? value >= max : value <= min;
        button.disabled = !there || value === null || end;
      }
    }
    $(".hold").hidden = !until;
    $(".until").textContent = until ? `Hold until ${until}` : "";
    $(".end").disabled = !ids.endHold;
    $(".normal").hidden = !ids.normal;
    for (const button of this.shadowRoot.querySelectorAll("[data-mode]")) {
      button.setAttribute("aria-pressed", String(there && climate.state === button.dataset.mode));
      button.disabled = !there;
    }
  }
}

if (globalThis.customElements && !customElements.get("heatbus-thermostat-card")) {
  customElements.define("heatbus-thermostat-card", HeatbusThermostatCard);
  window.customCards = window.customCards ?? [];
  window.customCards.push({
    type: "heatbus-thermostat-card",
    name: "heatbus thermostat",
    description: "A zone's temperature now and its normal one, and the hold running",
  });
}
