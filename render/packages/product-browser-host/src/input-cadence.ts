import type { RuntimeInputWireEvent } from './generated/contracts.js';

/** What the page's input cadence reads and where it sends, apart from the DOM. */
export interface ProductBrowserInputCadenceDependencies {
  readonly isReady: () => boolean;
  readonly enqueueOperation: <T>(operation: () => Promise<T>) => Promise<T>;
  readonly sampleInput: () => readonly RuntimeInputWireEvent[];
  readonly sendInput: (
    batch: readonly RuntimeInputWireEvent[],
  ) => Promise<void>;
  readonly onFailure: (cause: unknown) => void;
}

export interface ProductBrowserInputCadence {
  /**
   * Sends the page's input: on each animation frame, and when input arrives
   * between two of them.
   */
  readonly deliver: () => void;
  /** Waits for the current delivery and any coalesced follow-up. */
  readonly settle: () => Promise<void>;
  readonly dispose: () => void;
}

/**
 * Sends the page's typed input in order, one request at a time. Input ingress
 * is the only queue: while a delivery is under way later ones coalesce into
 * one follow-up, which takes whatever ingress holds by then. The host's own
 * scheduler decides when the input reaches the product.
 */
export function createProductBrowserInputCadence(
  dependencies: ProductBrowserInputCadenceDependencies,
): ProductBrowserInputCadence {
  let inFlight = false;
  let followUp = false;
  let disposed = false;
  let lastOperation: Promise<void> = Promise.resolve();

  const deliver = (): void => {
    if (disposed || !dependencies.isReady()) return;
    if (inFlight) {
      followUp = true;
      return;
    }
    inFlight = true;
    lastOperation = dependencies.enqueueOperation(async () => {
      const batch = dependencies.sampleInput();
      if (batch.length > 0) await dependencies.sendInput(batch);
    }).then(finish, (cause: unknown) => {
      dependencies.onFailure(cause);
      finish();
    });
  };

  const finish = (): void => {
    inFlight = false;
    const again = followUp;
    followUp = false;
    if (again) deliver();
  };

  return Object.freeze({
    deliver,
    settle: async (): Promise<void> => {
      while (inFlight) await lastOperation;
    },
    dispose: (): void => {
      disposed = true;
      followUp = false;
    },
  });
}
