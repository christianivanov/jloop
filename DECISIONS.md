# Decisiones

Registro de las decisiones que se van tomando durante el desarrollo, la más reciente al final.
Se escribe en español porque es para Christian; el código, la CLI y el README van en inglés.

Formato: fecha, decisión, motivo. Las que están marcadas como **pendiente** esperan respuesta.

---

## 2026-12-07 · Arranque

**D1. Se trabaja directamente sobre `main`.**
Lo pidió Christian. Un commit por bloque de trabajo con sentido propio.

**D2. La especificación se guarda en el repo, en `docs/SPEC.md`.**
Así cualquier sesión futura (o cualquier agente) parte del mismo documento. Se copia tal cual;
si cambia algo, se cambia allí y se anota aquí.

**D3. Este registro, `DECISIONS.md`, va en español.**
El README va en inglés, como pide la especificación.

**D4. El README describe el diseño de la v0.1 y avisa de que aún no funciona.**
Lleva un aviso de *pre-alpha* y una hoja de ruta con las fases. No se promete nada que no exista.

**D5. `.gitignore`: se añaden `/target/` (el de Cargo) y `.jloop/`.**
El `target/` de Cargo está en la raíz de este repo; no tiene nada que ver con el `target/` de los
proyectos Maven, que jloop nunca toca. `.jloop/` por si se prueba jloop contra el propio repo o
contra los fixtures.
Nota: el `.gitignore` heredado ignora `*.jar`. El jar del runner no se versiona: se construye.

## Contradicciones y huecos detectados en la especificación

**C1. 40 líneas frente a 10 fallos × 5 líneas de traza.** — *propuesta*
10 fallos con cabecera, mensaje y 5 líneas de traza son unas 70 líneas: no caben en 40.
Propuesta: manda el límite de 40 líneas. Se muestran fallos completos mientras quepan y se cierra
con `... and N more failures (see log)`. Nunca se corta un fallo a medias.

**C2. Rutas de los procesadores de anotaciones.** — *propuesta*
`help:effective-pom` da las coordenadas de `annotationProcessorPaths`, no los jars ni sus
dependencias transitivas. Resolverlas sin Maven obligaría a reimplementar la resolución.
Propuesta: en `init`, sacar los argumentos exactos que usa el plugin del compilador (por ejemplo
con `mvn -X compile` o un pom auxiliar con `dependency:build-classpath` sobre esas coordenadas).
Se decide en la fase 1 tras probarlo.

**C3. El jar del runner y la versión de JUnit.** — *propuesta*
El runner se compila una vez contra la API del Launcher (estable desde 1.x) con `--release 17`, y
en tiempo de ejecución se pone en el classpath el `junit-platform-launcher` que coincide con el
`junit-platform-engine` del proyecto. Para compilar el runner dentro de `cargo build` hace falta un
`build.rs` que llame a `javac`: construir jloop exige tener un JDK.

**C4. Escaneo de classpath fuera de Spring.**
Guice, CDI, Micronaut, `ServiceLoader` o la reflexión con nombres construidos en tiempo de
ejecución no aparecen en la constant pool. La herencia en los dos sentidos cubre la mayoría de
casos, pero no todos. Se anota como riesgo de falso verde para la fase 3.

## Entorno de la máquina

- Rust 1.100.0 (cargo 1.100.0).
- JDK: solo hay un `OpenJDK 25-loom` *early access* (x86_64). **pendiente**: conviene un JDK GA
  (21 o 25) para no depurar fallos de una build experimental.
- Maven: **no está instalado**, ni Homebrew ni SDKMAN. **pendiente**: hace falta para la fase 1.
