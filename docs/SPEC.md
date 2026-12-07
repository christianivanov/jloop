# jloop: comprobar cambios en Java en segundos

> `jloop` es un nombre provisional. Déjalo en una sola constante para poder cambiarlo.

## 1. Qué es

Una CLI en Rust para proyectos Java con Maven. Cuando un agente de código (Claude Code, Cursor, Codex) cambia algo, ejecuta `jloop test` en vez de `mvn test`. La herramienta compila sin pasar por Maven, lanza **solo los tests afectados** y devuelve **un resumen corto**.

No lleva IA dentro: la IA es quien la usa. Maven sigue siendo la comprobación final (`mvn verify`).

Es un proyecto hobby: prima que sea pequeño, correcto y divertido.

## 2. Reglas que no se negocian

1. **Cero falsos verdes.** Si `mvn test` fallaría, `jloop test` no puede decir que todo va bien. Ante la duda, se lanzan más tests.
2. **Nunca escribir en `target/`.** Todo lo propio va en `.jloop/`.
3. **Si algo no se soporta, se dice y se usa Maven.** Nada de adivinar.
4. **Sin red ni telemetría propias.** Solo Maven puede descargar cosas.
5. **Trabajar por fases.** Al acabar cada fase: tests en verde, resumen de lo hecho y parar hasta que Christian dé el visto bueno.

## 3. Alcance de la v0.1

| Entra | No entra todavía |
|---|---|
| Maven, un solo módulo | Gradle, multimódulo |
| Java 17 o superior | Kotlin, Groovy, Scala |
| JUnit Platform (JUnit 5 y 6) | TestNG, JUnit 4 sin Vintage |
| Lombok y otros procesadores de anotaciones | Plugins que generan código |
| macOS y Linux | Windows |

Lo que no entra se detecta en `jloop init` y se explica con un mensaje claro.

## 4. Comandos

```text
jloop init          Prepara el proyecto y ejecuta todos los tests una vez
jloop test          Compila y lanza los tests afectados
jloop test --all    Lanza todos los tests sin pasar por Maven
jloop why <Test>    Explica por qué se ha elegido ese test
jloop clean         Borra .jloop/
```

### Códigos de salida

| Código | Significado |
|---|---|
| 0 | Todo lo ejecutado pasa |
| 1 | Fallan tests |
| 2 | No compila |
| 3 | Error de jloop o de configuración |

### Formato de salida

Está pensado para que lo lea un agente: sin colores si no hay terminal, sin barras de progreso y con 40 líneas como máximo.

```text
FAIL 11 passed, 1 failed (12 of 2000 tests, 1.8s)
CuotaServiceTest.redondea:84
  expected 2.10 but was 2.15
  at CuotaService.redondear(CuotaService.java:41)
log: .jloop/last.log
```

- Como máximo 10 fallos, con 5 líneas de traza por fallo y solo de clases del proyecto.
- Manda el límite de 40 líneas. La primera línea (resumen) y la última (`log:`) se muestran siempre.
  Entre ellas van fallos completos mientras quepan; si sobran, se cierra con
  `... and N more failures (see log)`. Nunca se corta un fallo a medias. (Decisión C1.)
- El registro completo siempre queda en `.jloop/last.log`.
- Si no hay tests afectados: `OK 0 affected tests. Nothing was verified beyond compilation.`
- Si se recurre a Maven: `FALLBACK mvn test: pom.xml changed`, y después el mismo resumen leyendo `target/surefire-reports/*.xml`.

## 5. Cómo funciona

### 5.1 `jloop init`

1. Comprueba que el proyecto entra en el alcance.
2. Ejecuta `mvn -X clean test` (usa `./mvnw` si existe). Si falla, avisa y se detiene: hace falta partir de verde.
   El `clean` obliga a Maven a recompilar: si no compila nada, `-X` no muestra las opciones de `javac`.
3. Obtiene el classpath con `mvn dependency:build-classpath`.
4. Lee de la salida de `-X` las opciones exactas que Maven pasa a `javac` en cada ejecución (`default-compile`
   y `default-testCompile`): versión, `-parameters`, argumentos y rutas de procesadores de anotaciones, además del
   classpath y las carpetas de fuentes. De `mvn help:effective-pom` lee la configuración de Surefire y la que
   sirve para saber si el proyecto entra en el alcance. (Decisión C2.)
5. Si hay configuración que no sabe reproducir (por ejemplo `argLine`, variables de entorno o filtros de tests), la lista y marca el proyecto para usar siempre Maven.
6. Copia de `target/` a `.jloop/` los recursos ya procesados (todo lo que no sea `.class`).
7. Compila con jloop, ejecuta todos los tests y guarda el estado inicial.
8. Añade `.jloop/` a `.gitignore` y un bloque a `CLAUDE.md` y `AGENTS.md` (si no existe ninguno, crea `CLAUDE.md`). El bloque va entre marcas para poder repetir `init` sin duplicarlo:

```markdown
<!-- jloop:start -->
To check Java changes, run `jloop test` instead of `mvn test`.
Run `mvn verify` once before finishing the task.
<!-- jloop:end -->
```

### 5.2 `jloop test`

1. Toma un bloqueo (`.jloop/lock`) por si hay varios agentes a la vez.
2. Si ha cambiado `pom.xml`, `.mvn/`, cualquier recurso o la versión del JDK: usa Maven. Si Maven pasa, rehace el estado.
3. Compila **todo el módulo** con `javac` en una carpeta nueva. Nada de compilación incremental en la v0.1: es más simple y evita errores difíciles.
4. Calcula el hash de cada `.class` y lo compara con el estado guardado. Las clases con hash distinto, nuevas o borradas son **las que han cambiado**.
5. Elige los tests afectados (5.3) y les suma los **pendientes**: los que fallaron la última vez.
6. Los ejecuta en una JVM nueva.
7. Guarda el estado solo si la ejecución ha terminado. Los que fallan quedan como pendientes. Si se interrumpe, no se toca el estado.

> Comparar los `.class` y no los `.java` es intencionado: `javac` copia las constantes `static final` dentro de las clases que las usan. Si cambia la constante, cambia también el `.class` de quien la usa y se detecta solo.

### 5.3 Qué tests están afectados

Un grafo de dependencias entre las clases del proyecto, sacado de los `.class` con un lector propio en Rust (basta con la constant pool, la superclase y las interfaces).

- **A depende de B** si en cualquier texto Utf8 de A aparece el nombre de B, en formato `com/x/B`, `Lcom/x/B;` o `com.x.B`. Así se cubren también las anotaciones y los `Class.forName("...")` literales.
- **Herencia en los dos sentidos:** si B implementa o extiende S, S también depende de B. Es necesario por la inyección de dependencias: el test conoce la interfaz y Spring pone la implementación.
- Las clases internas (`Foo$Bar`) cuentan como parte de `Foo`.
- Se usa la unión del grafo anterior y el nuevo, para no perder clases borradas.
- **Afectado** = todo test que llega a una clase cambiada siguiendo el grafo.

**Tests de Spring:** si un test usa el contexto de Spring (directamente, por herencia o por una anotación propia), se lanza ante cualquier cambio en `src/main`.

### 5.4 Ejecución de los tests

- Un pequeño programa Java, el `runner`, recibe la lista de clases, las lanza con la JUnit Platform Launcher API y escribe el resultado en un archivo JSON. No uses la salida estándar para eso: los tests también escriben ahí.
- El runner va dentro del binario de Rust como **código fuente** (`include_str!`). `jloop init` lo compila con
  el `javac` del usuario contra el `junit-platform-launcher` del proyecto y lo deja en `.jloop/runner/`. Si
  cambia el JDK, la versión de JUnit o el propio código del runner, se recompila. Construir jloop no exige
  tener un JDK. (Decisión C3.)
- La versión de `junit-platform-launcher` debe coincidir con la de `junit-platform-engine` del proyecto. Si no
  está ya en el classpath de tests, se descarga con Maven durante `init`.
- Si la JVM muere sin escribir el JSON completo, es un error (código 3), nunca un verde.
- El directorio de trabajo es la raíz del proyecto, igual que en Surefire.

### 5.5 Trampas conocidas

- Desde el JDK 23, `javac` no ejecuta procesadores de anotaciones por defecto: Lombok necesita `-processorpath` o `-proc:full`.
- Spring necesita compilar con `-parameters`.
- El classpath puede ser enorme: pásalo con un archivo de argumentos (`@archivo`).
- Respeta los nombres de test de Surefire: `Test*`, `*Test`, `*Tests`, `*TestCase`.
- `package-private` entre `main` y `test`: compílalos por separado, primero `main`.

## 6. Estructura

```text
jloop/
├── Cargo.toml
├── LICENSE              Apache-2.0
├── README.md            en inglés
├── src/
│   ├── main.rs          CLI
│   ├── maven.rs         classpath, effective-pom y fallback
│   ├── compile.rs       javac
│   ├── classfile.rs     lector de .class
│   ├── graph.rs         dependencias y selección
│   ├── run.rs           lanza el runner y lee el JSON
│   ├── state.rs         .jloop/, hashes y bloqueo
│   └── report.rs        salida corta
├── runner/              código fuente Java del runner (se compila en `init`)
└── tests/
    └── fixtures/        proyectos Maven pequeños
```

Dependencias de Rust: `clap`, `serde`, `serde_json`, `anyhow`, `blake3`, `roxmltree`, `walkdir`. Cualquier otra, pregunta antes. Sin `async`: no hace falta.

Código, comentarios, mensajes de la CLI y README en inglés. Las explicaciones a Christian, en español.

## 7. Fases

### Fase 1: ejecutar sin Maven
`init` y `test --all` en un proyecto de ejemplo con JUnit y Lombok.

**Hecho cuando:**
- `jloop test --all` ejecuta los mismos tests que `mvn test` y con el mismo resultado.
- Un test roto da código 1, un error de compilación da 2 y una JVM que muere a mitad da 3.
- La salida cumple el formato de la sección 4.

### Fase 2: elegir los tests
Lector de `.class`, grafo, `jloop test` y `jloop why`.

**Hecho cuando** hay un test automático para cada caso:
- cambia una clase y se lanzan solo los tests que la usan
- cambia una implementación y el test solo conoce la interfaz
- cambia una constante `static final`
- se borra una clase
- cambia una clase interna
- un test usa el contexto de Spring
- un test que falló se vuelve a lanzar aunque no haya cambios nuevos
- cambia `pom.xml` o un recurso y se usa Maven

### Fase 3: demostrar que no miente y que es más rápido
Dos proyectos reales: `spring-petclinic` y `apache/commons-lang`. Anota el commit exacto de cada uno. Si alguno no entra en el alcance, dilo y propón otro.

1. **Fiabilidad:** un script introduce un error en una clase (invertir una condición, por ejemplo), ejecuta `mvn test` y `jloop test`, compara y deshace el cambio. Repetir con 30 clases por proyecto. **Todo test que falle en Maven debe fallar también en jloop.**
2. **Velocidad:** tiempo de `mvn test`, `jloop test --all` y `jloop test`, con la mediana de 5 ejecuciones. Anotar también qué porcentaje de tests se lanza.

**Hecho cuando** hay 0 falsos verdes y los resultados, buenos o malos, están en `BENCHMARK.md`.

### Fase 4: Java siempre arrancado (opcional)
Un proceso que mantiene `javac` caliente entre ejecuciones. **Solo si la fase 3 demuestra que arrancar Java o compilar es una parte importante del tiempo.** Antes de programar, presenta los números.

## 8. Empieza por aquí

1. Lee este documento entero.
2. Dime en español, en 10 líneas como máximo, qué vas a hacer en la fase 1 y qué ves mal planteado.
3. Comprueba qué versiones de Rust, Java y Maven hay en la máquina.
4. Espera mi visto bueno y haz **solo la fase 1**.
