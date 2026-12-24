import { useState } from "react";
import { AREAS, NUMBERS, isBit, readRegister, type Area, type Register } from "../../lib/connection";
import type { StepProps } from "./Where";

const START = { name: "", number: "", area: "holding_register" as Area, type: "int16", swapped: false };

/** A Modbus device cannot say what it has. Its manual can, so this asks for
 *  one line of the manual at a time, the way manuals print it. */
export function Registers({ draft: d, change }: StepProps) {
  const [row, setRow] = useState(START);
  const [problem, setProblem] = useState<string | null>(null);
  const read = row.number.trim().length > 0 ? readRegister(row.number, row.area) : null;
  const area = read !== null && "area" in read ? read.area : row.area;
  const long = !isBit(area) && !row.type.endsWith("16");

  const add = () => {
    const name = row.name.trim();
    if (name.length === 0) return setProblem("Give it a name");
    if (read === null || "problem" in read) return setProblem(read === null ? "Type the register's number" : read.problem);
    // What goes in the raw topic. Letters, digits and a few marks.
    const address = name.replace(/[^A-Za-z0-9_.:/-]+/g, "_");
    if (d.signals.some((s) => s.address === address)) return setProblem(`There is already one called ${name}`);
    const register: Register = { area: read.area, address: read.address, type: isBit(read.area) ? "bool" : row.type };
    if (long && row.swapped) register.word_order = "little";
    change({ ...d, signals: [...d.signals, { address, name, register }] });
    setProblem(null);
    setRow({ ...START, area: read.area, type: row.type, swapped: row.swapped });
  };

  return (
    <fieldset className="register">
      <legend>Add a register from the device's manual</legend>
      <div className="step__pair">
        <label className="door__field">
          Name
          <input value={row.name} placeholder="Temperature" onChange={(e) => setRow({ ...row, name: e.target.value })} />
        </label>
        <label className="door__field">
          Register
          <input value={row.number} placeholder="40101" inputMode="numeric"
            onChange={(e) => setRow({ ...row, number: e.target.value })}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                add();
              }
            }} />
          <span className="field__hint">
            {read !== null && "area" in read
              ? `${AREAS.find(([a]) => a === read.area)?.[1]} ${read.address}, counting from 0`
              : "As the manual prints it, or counting from 0"}
          </span>
        </label>
        <label className="door__field">
          Kind
          <select value={area} onChange={(e) => setRow({ ...row, area: e.target.value as Area })}>
            {AREAS.map(([v, label]) => <option key={v} value={v}>{label}</option>)}
          </select>
        </label>
        {!isBit(area) ? (
          <label className="door__field">
            Number
            <select value={row.type} onChange={(e) => setRow({ ...row, type: e.target.value })}>
              {NUMBERS.map(([v, label]) => <option key={v} value={v}>{label}</option>)}
            </select>
          </label>
        ) : null}
      </div>
      {long ? (
        <label className="tick">
          <input type="checkbox" checked={row.swapped} onChange={(e) => setRow({ ...row, swapped: e.target.checked })} />
          The manual says “word swapped” or “little endian words”
        </label>
      ) : null}
      {problem ? <p className="door__error" role="alert">{problem}</p> : null}
      <button type="button" className="form__add" onClick={add}>Add register</button>
    </fieldset>
  );
}
