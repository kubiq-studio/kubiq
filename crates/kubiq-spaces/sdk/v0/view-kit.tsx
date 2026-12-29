// The module `kubiq/nsh/kit` of an NSH view: the controls of Kubiq. `view.d.ts` has its contract.
// Surfaces are square, and a coloured left edge says what a thing is (`crates/kubiq/src/ui/kit/controls.rs`).
// The colours and the sizes `kit-*` are tokens that the interface sets, also in a view with
// `look: "standard"` (`crates/kubiq/src/ui/spaces/nsh.rs`).

import { Text, View } from "nsh";
import { Button as Press, Input } from "nsh/base";

const EDGE = {
  neutral: "border-border",
  accent: "border-primary",
  success: "border-success",
  warning: "border-warning",
  danger: "border-destructive",
  info: "border-info",
};
const edge = (tone) => EDGE[tone] ?? EDGE.neutral;

const DOT = {
  neutral: "bg-muted-foreground",
  accent: "bg-primary",
  success: "bg-success",
  warning: "bg-warning",
  danger: "bg-destructive",
  info: "bg-info",
};

const LOOK = {
  primary: "px-2.5 bg-primary text-primary-foreground hover:bg-primary-muted",
  secondary: "px-2.5 border border-border bg-card text-foreground hover:bg-accent",
  ghost: "px-2 text-muted-foreground hover:bg-accent hover:text-foreground",
  danger: "px-2.5 border border-destructive bg-card text-destructive hover:bg-destructive-soft",
};
const OFF = {
  primary: "px-2.5 bg-disabled text-disabled-foreground",
  secondary: "px-2.5 border border-border bg-disabled text-disabled-foreground",
  ghost: "px-2 text-disabled-foreground",
  danger: "px-2.5 border border-border bg-disabled text-disabled-foreground",
};

export function Panel(props) {
  return (
    <View class={`flex-1 bg-background text-(length:--kit-base) leading-normal text-foreground ${props.class ?? ""}`} style={props.style}>
      {props.children}
    </View>
  );
}

export function Card(props) {
  const look = () =>
    `border-l-2 ${props.selected ? "border-primary bg-primary-soft" : `${edge(props.tone)} bg-card`}`;
  return (
    <If
      when={props.onPress}
      else={<View class={`${look()} ${props.class ?? ""}`} style={props.style}>{props.children}</View>}
    >
      <Press
        onPress={() => props.onPress()}
        selected={!!props.selected}
        class={`${look()} hover:bg-accent focus-visible:border-ring ${props.class ?? ""}`}
        style={props.style}
      >
        {props.children}
      </Press>
    </If>
  );
}

export function Button(props) {
  const look = () => (props.disabled ? OFF : LOOK)[props.variant ?? "secondary"] ?? LOOK.secondary;
  return (
    <Press
      onPress={() => props.onPress?.()}
      disabled={!!props.disabled}
      class={`h-[26px] shrink-0 flex-row items-center justify-center gap-1 text-(length:--kit-base) ${look()} focus-visible:border-b-2 focus-visible:border-ring ${props.class ?? ""}`}
      style={props.style}
    >
      {props.children}
    </Press>
  );
}

export function Choice(props) {
  return (
    <View class={`flex-row flex-wrap items-center gap-1 ${props.class ?? ""}`} style={props.style}>
      <Each of={props.options} key={(option) => option.value}>
        {(option) => (
          <Press
            onPress={() => props.onChange?.(option().value)}
            selected={option().value === props.value}
            class={`h-6 flex-row items-center border-l-2 px-2.5 font-mono text-(length:--kit-sm) hover:bg-accent focus-visible:border-ring ${
              option().value === props.value
                ? "border-primary bg-primary-soft text-foreground"
                : "border-border bg-card text-muted-foreground"
            }`}
          >
            <Text>{option().label ?? option().value}</Text>
          </Press>
        )}
      </Each>
    </View>
  );
}

export function Field(props) {
  return (
    <View
      class={`h-[30px] flex-row items-center border-l-2 bg-card px-2 focus-within:border-b-2 focus-within:border-ring ${edge(props.tone)} ${props.class ?? ""}`}
      style={props.style}
    >
      <Input
        value={props.value ?? ""}
        onChange={({ value }) => props.onChange?.(value)}
        onSubmit={() => props.onSubmit?.()}
        placeholder={props.placeholder ?? ""}
        masked={!!props.masked}
        class="flex-1 text-(length:--kit-base) text-foreground"
      />
    </View>
  );
}

export function Chip(props) {
  return (
    <View
      class={`h-[22px] shrink-0 flex-row items-center gap-1.5 border-l-2 bg-card px-1.5 ${edge(props.tone)} ${props.class ?? ""}`}
      style={props.style}
    >
      <View class={`size-[7px] rounded-full ${DOT[props.tone] ?? DOT.neutral}`} />
      <Text class="font-mono text-(length:--kit-xs) text-foreground">{props.label}</Text>
    </View>
  );
}

export function Label(props) {
  return (
    <Text class={`text-(length:--kit-xs) font-semibold text-faint-foreground ${props.class ?? ""}`}>
      {String(props.text).toUpperCase()}
    </Text>
  );
}
