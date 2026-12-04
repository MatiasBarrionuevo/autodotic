import { describe, expect, it } from "vitest";
import { generate, slug, validOwner } from "./branch";

describe("branch", () => {
  it("generates the ticket and plain forms", () => {
    expect(generate("mbarrionuevo", "PDS-1", "Fix login error", 3)).toBe("mbarrionuevo/PDS-1_fix-login-error");
    expect(generate("mbarrionuevo", null, "Fix login error", 3)).toBe("mbarrionuevo/fix-login-error");
    expect(generate("mbarrionuevo", null, "🔥", 7)).toBe("mbarrionuevo/task-7");
    expect(generate("o", null, "修复登录", 5)).toBe("o/task-5");
    expect(generate("o", "PDS-1", "🔥", 7)).toBe("o/PDS-1_task-7");
  });

  it("strips the task's ticket from the title, any case", () => {
    expect(slug("pds-1: Fix login", "PDS-1")).toBe("fix-login");
    expect(slug("PDS-1", "PDS-1")).toBe("");
    expect(slug("pds-1-fix", "PDS-1")).toBe("fix");
    expect(slug("PDS-2 fix", "PDS-1")).toBe("pds-2-fix");
    expect(slug("PDS-12 fix", "PDS-1")).toBe("pds-12-fix");
  });

  it("transliterates Latin letters; other scripts separate", () => {
    expect(slug("Corrección de Ñandú", null)).toBe("correccion-de-nandu");
    expect(slug("修复 login", null)).toBe("login");
  });

  it("cuts at 50 characters, at a hyphen when possible", () => {
    const long = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu";
    const cut = slug(long, null);
    expect(cut.length).toBeLessThanOrEqual(50);
    expect(cut.endsWith("-")).toBe(false);
    expect(slug(long, null) + "-").toBe(long.replace(/ /g, "-").slice(0, cut.length + 1));
    expect(slug("a".repeat(70), null)).toBe("a".repeat(50));
    expect(slug(`${"a".repeat(50)} tail`, null)).toBe("a".repeat(50));
  });

  it("validates owners", () => {
    for (const ok of ["mbarrionuevo", "m.b-x_1"]) expect(validOwner(ok)).toBe(true);
    for (const bad of ["", "-x", "M", "a/b", "mb..x", "mb.lock", "mb.", "x.lock"]) expect(validOwner(bad)).toBe(false);
    expect(validOwner("m.lockx")).toBe(true);
  });
});
