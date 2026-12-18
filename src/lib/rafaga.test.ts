import { describe, expect, it } from "vitest";
import { esCampoDeTexto, sinSuavizar } from "./rafaga";

describe("sinSuavizar", () => {
	it("cambia smooth por auto y conserva el resto", () => {
		expect(sinSuavizar({ block: "nearest", behavior: "smooth" })).toEqual({ block: "nearest", behavior: "auto" });
	});
	it("no toca lo que no es smooth", () => {
		const o = { top: 10, behavior: "auto" };
		expect(sinSuavizar(o)).toBe(o);
		expect(sinSuavizar(true)).toBe(true);
		expect(sinSuavizar(undefined)).toBe(undefined);
	});
	it("no modifica el objeto original", () => {
		const o = { behavior: "smooth" };
		sinSuavizar(o);
		expect(o.behavior).toBe("smooth");
	});
});

describe("esCampoDeTexto", () => {
	it("reconoce campos de texto", () => {
		for (const tagName of ["INPUT", "TEXTAREA", "SELECT"]) {
			expect(esCampoDeTexto({ tagName } as unknown as EventTarget)).toBe(true);
		}
		expect(esCampoDeTexto({ tagName: "DIV", isContentEditable: true } as unknown as EventTarget)).toBe(true);
	});
	it("botones, cards y nulos no lo son", () => {
		expect(esCampoDeTexto({ tagName: "BUTTON" } as unknown as EventTarget)).toBe(false);
		expect(esCampoDeTexto(null)).toBe(false);
		expect(esCampoDeTexto({} as EventTarget)).toBe(false);
	});
});
