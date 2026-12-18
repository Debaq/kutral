// Desplazamiento que responde al soltar la tecla o la rueda.
//
// Con el scroll asíncrono de WebKit apagado (webkit_scroll.rs, deadlock de
// WebKitGTK 2.54) el desplazamiento corre en el hilo principal. Tres cosas lo
// atrasaban hasta seguir moviéndose segundos después de soltar:
//
// 1. Flecha mantenida: el teclado repite ~30 veces/s y cada repetición mueve
//    el foco y arranca un scrollIntoView suave. Si el hilo no alcanza, las
//    repeticiones se encolan. Aquí se deja pasar como mucho una repetición por
//    cuadro pintado; las demás se descartan antes de llegar a ningún handler.
// 2. Animación suave durante la ráfaga: mientras la tecla está mantenida, los
//    scroll* con behavior "smooth" se hacen instantáneos (una pulsación suelta
//    conserva la animación).
// 3. Hover al pasar: al desplazarse, las cards cruzan bajo el cursor y cada
//    una dispara su hover (transform + sombra). Mientras dura el scroll, la
//    raíz lleva la clase `desplazando` y el CSS (tokens.css) apaga los
//    eventos de puntero de los [data-nav]. Los contenedores con scroll no son
//    [data-nav], así que la rueda los sigue moviendo.
//
// La animación suave de la rueda se apaga en Rust (lib.rs,
// set_enable_smooth_scrolling): cada paso de la rueda salta directo.

const TECLAS = new Set(["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "PageUp", "PageDown"]);
/** Tras el último evento de scroll, cuánto sigue la raíz con `desplazando`. */
const REPOSO_MS = 150;
/** Una tecla cuenta como mantenida hasta este tiempo después de su última
 * repetición (el teclado repite cada ~30 ms). Caduca sola: si el keyup se
 * pierde (p. ej. se entra al video con la flecha apretada), nada queda
 * trabado. */
const MANTENIDA_MS = 250;
/** Si el cuadro no llega (página oculta: rAF no corre), se deja pasar igual
 * la siguiente repetición tras este tiempo. */
const CUADRO_MAX_MS = 200;

/** Campos de texto: ahí las flechas mueven el cursor y no se tocan. */
export function esCampoDeTexto(el: EventTarget | null): boolean {
	if (!el || typeof (el as HTMLElement).tagName !== "string") return false;
	const e = el as HTMLElement;
	const tag = e.tagName;
	return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || e.isContentEditable === true;
}

/** Opciones de scroll con "smooth" cambiado a "auto"; el resto, igual. */
export function sinSuavizar<T>(opciones: T): T {
	if (opciones && typeof opciones === "object" && (opciones as { behavior?: string }).behavior === "smooth") {
		return { ...opciones, behavior: "auto" };
	}
	return opciones;
}

let instalado = false;

export function instalarRafaga(): () => void {
	if (instalado || typeof window === "undefined") return () => {};
	instalado = true;
	const raiz = document.documentElement;
	let ultimaRepeticion = -Infinity; // performance.now() de la última que pasó
	let esperandoCuadro = false; // ya pasó una repetición y no se pintó cuadro
	let timerReposo: ReturnType<typeof setTimeout> | null = null;
	const mantenida = () => performance.now() - ultimaRepeticion < MANTENIDA_MS;

	// La clase se va sola REPOSO_MS después del último evento; mientras la
	// tecla repite (cada ~30 ms) o la rueda gira, se renueva.
	const desplazando = () => {
		raiz.classList.add("desplazando");
		if (timerReposo) clearTimeout(timerReposo);
		timerReposo = setTimeout(() => {
			timerReposo = null;
			raiz.classList.remove("desplazando");
		}, REPOSO_MS);
	};

	const onKeyDown = (e: KeyboardEvent) => {
		if (!TECLAS.has(e.key) || esCampoDeTexto(e.target)) return;
		if (!e.repeat) return; // pulsación suelta: todo como siempre
		const ahora = performance.now();
		if (esperandoCuadro && ahora - ultimaRepeticion < CUADRO_MAX_MS) {
			e.preventDefault();
			e.stopImmediatePropagation();
			return;
		}
		ultimaRepeticion = ahora;
		esperandoCuadro = true;
		desplazando();
		// Libera la siguiente repetición recién cuando se pintó un cuadro: si
		// el hilo está ocupado, no se acumulan.
		requestAnimationFrame(() => {
			esperandoCuadro = false;
		});
	};

	const onKeyUp = (e: KeyboardEvent) => {
		if (!TECLAS.has(e.key)) return;
		ultimaRepeticion = -Infinity;
		esperandoCuadro = false;
	};

	const onBlur = () => {
		ultimaRepeticion = -Infinity;
		esperandoCuadro = false;
	};

	// Durante la ráfaga, nada de animación suave en el scroll por código.
	const proto = Element.prototype;
	const originales = {
		scrollIntoView: proto.scrollIntoView,
		scrollTo: proto.scrollTo,
		scrollBy: proto.scrollBy,
	};
	proto.scrollIntoView = function (this: Element, arg?: boolean | ScrollIntoViewOptions) {
		return originales.scrollIntoView.call(this, mantenida() ? sinSuavizar(arg) : arg);
	};
	proto.scrollTo = function (this: Element, ...args: unknown[]) {
		if (mantenida() && args.length === 1) args[0] = sinSuavizar(args[0]);
		return (originales.scrollTo as (...a: unknown[]) => void).apply(this, args);
	};
	proto.scrollBy = function (this: Element, ...args: unknown[]) {
		if (mantenida() && args.length === 1) args[0] = sinSuavizar(args[0]);
		return (originales.scrollBy as (...a: unknown[]) => void).apply(this, args);
	};

	// Captura en window: corre antes que cualquier otro handler de teclas.
	window.addEventListener("keydown", onKeyDown, { capture: true });
	window.addEventListener("keyup", onKeyUp, { capture: true });
	window.addEventListener("blur", onBlur);
	window.addEventListener("wheel", desplazando, { capture: true, passive: true });

	return () => {
		window.removeEventListener("keydown", onKeyDown, { capture: true });
		window.removeEventListener("keyup", onKeyUp, { capture: true });
		window.removeEventListener("blur", onBlur);
		window.removeEventListener("wheel", desplazando, { capture: true });
		proto.scrollIntoView = originales.scrollIntoView;
		proto.scrollTo = originales.scrollTo;
		proto.scrollBy = originales.scrollBy;
		if (timerReposo) clearTimeout(timerReposo);
		raiz.classList.remove("desplazando");
		instalado = false;
	};
}
