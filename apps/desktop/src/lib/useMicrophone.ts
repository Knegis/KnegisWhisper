import { useCallback, useEffect, useRef, useState } from "react";
import { checkMicrophone, getInputDevice, getInputDevices, setInputDevice, type MicrophoneCheck } from "./ipc";
import { meetingMicrophone } from "./meetingView";
import { refusalText } from "./refusal";
import { message, useRefresh } from "./useRefresh";

export function useMicrophone(cycle: number, save: (id: string | null) => Promise<void> = setInputDevice) {
  const loadMicrophone = useCallback(async () => {
    const [devices, chosen] = await Promise.all([getInputDevices(), getInputDevice()]);
    return { devices, chosen };
  }, []);
  const microphoneRefresh = useRefresh(loadMicrophone);
  const microphoneRead = microphoneRefresh.data ?? null;
  const microphone = meetingMicrophone(microphoneRead?.devices ?? null, microphoneRead?.chosen ?? null);
  /**
   * The five-second "Test microphone" (KNEG-364): listening, what it heard,
   * or why it couldn't. `null` before the first. Start is held while it
   * listens, and a choice made meanwhile applies to the next check -- this
   * one keeps the microphone it opened, as a meeting does.
   */
  const [check, setCheck] = useState<
    | { state: "listening" }
    | { state: "done"; result: MicrophoneCheck }
    | { state: "failed"; error: string; refusal: string | null }
    | null
  >(null);
  const checking = check?.state === "listening";
  const checkGeneration = useRef(0);
  useEffect(() => () => { checkGeneration.current++; }, []);
  useEffect(() => { checkGeneration.current++; setCheck(null); }, [cycle]);
  const chooseMicrophone = (id: string) => {
    checkGeneration.current++; setCheck(null);
    return microphoneRefresh.guard(() => save(id || null));
  };
  // "Test microphone": Rust opens the saved microphone for five seconds and
  // sends its level as `microphone-check` meanwhile (KNEG-364). Its refusals
  // -- a meeting under way, a dictation recording, a check already running --
  // carry a busy code, and `FailureLine` shows them as the line itself.
  const testMicrophone = () => {
    if (checking) return;
    const generation = ++checkGeneration.current;
    setCheck({ state: "listening" });
    checkMicrophone()
      .then((result) => { if (generation === checkGeneration.current) setCheck({ state: "done", result }); })
      .catch((cause: unknown) => { if (generation === checkGeneration.current) setCheck({ state: "failed", error: message(cause), refusal: refusalText(cause) }); });
  };
  return { microphone, microphoneRefresh, checking, check, chooseMicrophone, testMicrophone };
}
