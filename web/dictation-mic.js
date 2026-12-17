// The microphone for dictation: one tab holds it at a time, and whatever is in its way is said in
// words. The sound is handed over in blocks and kept nowhere here.

const LOCK = "aeon-microphone";
/** Settles once every turn this tab asked for is over, so that it never stands in its own way. */
let over = Promise.resolve();

async function takeTurn() {
  if (!navigator.locks) return () => {};
  return new Promise((resolve, reject) => {
    const turn = (lock) => {
      if (!lock) throw new Error("Aeon is already listening in another tab. Stop it there first.");
      return new Promise((release) => resolve(release));
    };
    over = over.then(() => navigator.locks.request(LOCK, { ifAvailable: true }, turn)).catch(reject);
  });
}

/** What is in the way of the microphone, and what to do about it. */
export function trouble(error) {
  switch (error.name) {
    case "NotAllowedError":
      return /system/i.test(error.message)
        ? "Your system keeps the microphone from this browser. Allow it in the system's privacy settings, then try again."
        : "The browser did not give Aeon the microphone. Allow it for this page, next to the address, then try again.";
    case "NotFoundError":
      return "There is no microphone on this device. Plug one in, then try again.";
    case "NotReadableError":
      return "The microphone is there but gives no sound. Another program may be holding it.";
    case "SecurityError":
      return "This page may not use a microphone. Open Aeon over HTTPS, or at a loopback address.";
    default:
      return `The microphone could not be opened: ${error.message}`;
  }
}

async function goneBecause() {
  const permission = await navigator.permissions?.query({ name: "microphone" }).catch(() => null);
  return permission?.state === "denied" || permission?.state === "prompt"
    ? "The browser took the microphone back."
    : "The microphone went away. Was it unplugged?";
}

/** An audio context that keeps no time with a speaker where the browser allows it: sleeping
 *  Bluetooth headphones would otherwise hold up the microphone. */
function silentContext() {
  try {
    return new AudioContext({ sinkId: { type: "none" } });
  } catch {
    return new AudioContext();
  }
}

/**
 * Opens the microphone, which may ask the operator first. `onSound` gets `{samples, level}` for
 * every 40 ms block, and `onLost` is told once, in words, if the microphone goes away by itself.
 * Rejects with what is in the way, in words.
 */
export async function openMicrophone({ onSound, onLost }) {
  const release = await takeTurn();
  let stream;
  let context;
  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    stream?.getTracks().forEach((track) => track.stop());
    context?.close().catch(() => {});
    release();
  };
  try {
    stream = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
    });
    context = silentContext();
    await context.audioWorklet.addModule(new URL("./dictation-worklet.js", import.meta.url));
    const down = new AudioWorkletNode(context, "aeon-dictation", {
      numberOfOutputs: 0, channelCount: 1, channelCountMode: "explicit",
    });
    down.port.onmessage = ({ data }) => closed || onSound(data);
    down.addEventListener("processorerror", () => closed || onLost("The microphone stopped working."));
    context.createMediaStreamSource(stream).connect(down);
    await context.resume();
  } catch (error) {
    close();
    throw new Error(trouble(error), { cause: error });
  }
  const [track] = stream.getAudioTracks();
  // Not fired by `close`: only when the device or the permission went from under the page.
  track.addEventListener("ended", async () => {
    const why = await goneBecause();
    if (!closed) onLost(why);
  });
  return { name: track.label, muted: () => track.muted, close };
}
