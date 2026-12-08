/**
 * @file keepEnter.ts
 * @brief Key handler for text boxes inside the tile editor <form>, where Enter would save the
 *        tile and close the editor.
 */
import type React from "react";

export const keepEnter = (e: React.KeyboardEvent) => {
  if (e.key === "Enter") e.preventDefault();
};
