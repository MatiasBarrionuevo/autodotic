import { describe, expect, it } from "vitest";
import { shortPr } from "./pr";

describe("shortPr", () => {
  it("shortens_a_canonical_pr_url", () => {
    expect(shortPr("https://github.com/acme/widgets/pull/2173")).toBe("acme/widgets#2173");
  });
  it("leaves_other_text_alone", () => {
    expect(shortPr("not a url")).toBe("not a url");
    expect(shortPr("https://github.com/acme/widgets/issues/3")).toBe("https://github.com/acme/widgets/issues/3");
  });
});
