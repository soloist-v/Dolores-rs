import segmented from "./AdditionalParamsSegmentedControl.svelte";
import select from "./AdditionalParamsSelectControl.svelte";
import slider from "./AdditionalParamsSliderControl.svelte";
import number from "./AdditionalParamsNumberControl.svelte";
import text from "./AdditionalParamsTextControl.svelte";
import type { Component } from "svelte";
import type { AdditionalParamComponentName } from "../../api/contracts/settings";
import type { AdditionalParamControlProps } from "../../api/contracts/settings";

import switchControl from "./AdditionalParamsSwitchControl.svelte";

export const ADDITIONAL_PARAM_COMPONENTS: Record<
  AdditionalParamComponentName,
  Component<AdditionalParamControlProps>
> = { segmented, select, switch: switchControl, slider, number, text };
