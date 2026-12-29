import { buildGreeting } from "./greeter";

const names = ["Rune", "TypeScript", "Rust"];

for (const name of names) {
    console.log(buildGreeting(name));
}
