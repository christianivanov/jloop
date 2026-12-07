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

**C1. 40 líneas frente a 10 fallos × 5 líneas de traza.** — *aceptada*
10 fallos con cabecera, mensaje y 5 líneas de traza son unas 70 líneas: no caben en 40.
Propuesta: manda el límite de 40 líneas. Se muestran fallos completos mientras quepan y se cierra
con `... and N more failures (see log)`. Nunca se corta un fallo a medias.
Christian añade: la primera línea (resumen) y la última (`log:`) se muestran siempre. Recogido en
SPEC.md §4.

**C2. Rutas de los procesadores de anotaciones.** — *aceptada*
`help:effective-pom` da las coordenadas de `annotationProcessorPaths`, no los jars ni sus
dependencias transitivas. Resolverlas sin Maven obligaría a reimplementar la resolución.
Propuesta: en `init`, sacar los argumentos exactos que usa el plugin del compilador (por ejemplo
con `mvn -X compile` o un pom auxiliar con `dependency:build-classpath` sobre esas coordenadas).
Se decide en la fase 1 tras probarlo.
Christian: probar primero con lo que imprime `mvn -X`, que es la fuente más fiable también para
`--release` y `-parameters`; ojo, si Maven no recompila nada no imprime las opciones. Ver D8.

**C3. El jar del runner y la versión de JUnit.** — *cambiada por Christian*
El runner se compila una vez contra la API del Launcher (estable desde 1.x) con `--release 17`, y
en tiempo de ejecución se pone en el classpath el `junit-platform-launcher` que coincide con el
`junit-platform-engine` del proyecto. Para compilar el runner dentro de `cargo build` hace falta un
`build.rs` que llame a `javac`: construir jloop exige tener un JDK.
Christian lo cambia: nada de `build.rs` ni de jar incrustado. El runner va en el binario como código
fuente (`include_str!`) y `jloop init` lo compila con el `javac` del usuario contra el
`junit-platform-launcher` de su proyecto, en `.jloop/runner/`. Si cambia el JDK o la versión de JUnit,
se recompila. Recogido en SPEC.md §5.4 y §6. Ver D9.

**C4. Escaneo de classpath fuera de Spring.**
Guice, CDI, Micronaut, `ServiceLoader` o la reflexión con nombres construidos en tiempo de
ejecución no aparecen en la constant pool. La herencia en los dos sentidos cubre la mayoría de
casos, pero no todos. Se anota como riesgo de falso verde para la fase 3.

## Entorno de la máquina

- Rust 1.100.0 (cargo 1.100.0). Mac Intel (i5 de dos núcleos, macOS 13), locale `es_ES`.
- JDK por defecto: un `OpenJDK 25-loom` *early access*. Sigue siéndolo (ver D6).
- Para este repo: Temurin 21.0.13.1+2 y Maven 3.9.16 (ver D6).

## 2026-12-07 · Fase 1

**D6. JDK 21 y Maven solo para este repo.**
Christian pidió un Temurin 21 GA sin cambiar el JDK por defecto. Tampoco había Maven. Los dos se
descargan con `dev/setup-tools.sh` (comprueba SHA-256 del JDK y SHA-512 de Maven) en
`~/.local/share/jloop-dev`, fuera de `~/Library/Java/JavaVirtualMachines`, así que
`/usr/libexec/java_home` no los ve: el JDK por defecto sigue siendo el 25-loom (comprobado).
`. dev/env.sh` pone `JAVA_HOME` y el `PATH` solo en la shell actual. Maven 3.9.16 y no 3.10.2: la
rama 3.9 es la que usan casi todos los proyectos.

**D7. Proyecto de ejemplo: `tests/fixtures/sample`.**
Un calculador de préstamos con Lombok (`@Value`, `@Builder`) declarado en
`annotationProcessorPaths` (así se prueba `-processorpath`), `-parameters`, `--release 17`, un
recurso en main y otro en test, acceso *package-private* desde los tests, `@Nested`, un test
parametrizado y uno `@Disabled`: 15 tests, 1 *skipped*. JUnit 5.14.5, compiler 3.14.1, Surefire
3.5.6. Probado también a mano con JUnit 6.1.3: funciona igual.

**D8. Opciones de `javac`: `mvn -X clean test` (C2).**
`init` ejecuta `mvn -X clean test`. El `clean` obliga a recompilar todo, así que `-X` siempre muestra
las opciones; además la línea base sale de una compilación limpia. Lo malo: borra el `target/` del
usuario. Lo hace Maven, solo en `init`, y es una operación normal de Maven.
De cada ejecución (`default-compile`, `default-testCompile`) se leen tres bloques: `Classpath:` y
`Source roots:` (una ruta por línea, sin ambigüedad) y `Command line options:` (una línea). De las
opciones se quitan las que nombran carpetas (`-d`, `-classpath`, `-sourcepath`, `-s`), que pone
jloop, y el resto se pasa tal cual: `-processorpath`, `-parameters`, `--release`, `-encoding`,
`-Werror`, `compilerArgs`… Si una ruta tiene espacios, la línea es ambigua: un valor llega hasta la
siguiente palabra que empieza por `-`. Si no se encuentran las opciones habiendo fuentes, `init` se
para con código 3.

**D9. El runner, compilado en `init` (C3).**
`runner/Runner.java` va en el binario con `include_str!`. `init` lo escribe en `.jloop/runner/src`
y lo compila con `--release 17` contra el classpath de tests y el launcher. Se recompila cuando
cambia la huella: huella del JDK + versión de JUnit Platform + hash del propio código del runner.
El `junit-platform-launcher` de la misma versión que `junit-platform-engine` se baja con
`mvn dependency:copy` a `.jloop/runner/lib/` solo si el proyecto no lo tiene ya (lo normal: el
agregador `junit-jupiter` no lo incluye, lo pone Surefire).

**D10. Protocolo del runner: JSON por líneas.**
La spec habla de "un archivo JSON". Es un archivo con un objeto JSON por línea (`start`, `finish`,
`done`) y un `flush` tras cada una. Así, si la JVM muere, se sabe qué test se estaba ejecutando. Sin
la línea `done`, o con la JVM terminando con código distinto de 0, la ejecución es un error (código
3) y el estado no se toca. El runner termina con `System.exit(0)`, como Surefire, para que los hilos
que dejen los tests no mantengan viva la JVM.

**D11. La JVM de tests imita a Surefire.**
Directorio de trabajo: la raíz del proyecto. `-ea` (Surefire activa las aserciones por defecto) y
`-Dbasedir=<raíz>`. Classpath en el orden de Surefire: `test-classes`, `classes`, dependencias en el
orden de Maven, luego el launcher y el runner. Los tests se descubren como Surefire: clases
`Test*`, `*Test`, `*Tests`, `*TestCase`, sin las anidadas (`$`), que JUnit encuentra por su clase
exterior. `init` comprueba que el JDK de jloop es el mismo con el que corre Maven (la línea
`runtime:` de `-X`).

**D12. `init` compara su ejecución con los informes de Surefire.**
Tras compilar y ejecutar todo con jloop, `init` compara por clase (tests, *skipped*, fallidos) con
`target/surefire-reports/TEST-*.xml`. Si no coincide, el proyecto queda marcado como "solo Maven"
y se explica la primera diferencia. Es el criterio de la fase 1 aplicado en cada proyecto real, no
solo en el de ejemplo.

**D13. Qué marca un proyecto como "solo Maven".**
- Cualquier *goal* que se ejecute en `mvn test` fuera de los seis conocidos (clean, resources,
  testResources, compile, testCompile, test con sus ejecuciones `default-*`). Se leen de las
  cabeceras `--- plugin:versión:goal (id) @ proyecto ---` del log, que dicen exactamente lo que se
  ejecutó. Ojo: `jacoco:prepare-agent` también cuenta, y spring-petclinic lo usa: se revisará en la
  fase 3.
- Configuración de Surefire fuera de una lista de claves que solo afectan a los informes
  (`trimStackTrace`, `reportsDirectory`…), y propiedades que Surefire lee solo (`argLine`, `groups`,
  `test`, `skipTests`, `surefire.*`…).
- Configuración del compilador que cambia qué se compila o con qué (`includes`, `excludes`,
  `compilerId`, `executable`…).
- Carpetas de fuentes dentro de `target/` (código generado por plugins), opciones de módulos
  (`--module-path`) y `-Xplugin`.
- Que la comparación de D12 no cuadre, o que jloop no compile lo que Maven compila.
En ese caso `init` termina con un aviso y `jloop test` usa siempre Maven (ver D28; en la fase 1
terminaba con código 3 y no se tocaban CLAUDE.md ni AGENTS.md).
Fuera de alcance, `init` se para con código 3: Gradle, multimódulo, Kotlin/Groovy/Scala,
`module-info.java`, TestNG, JUnit 4 sin Vintage, Java < 17, Windows.

**D14. El fallback a Maven queda para la fase 2.** — *superada por D27*
Está en los criterios de la fase 2 ("cambia pom.xml o un recurso y se usa Maven"). En la fase 1, si
cambian `pom.xml`, `.mvn/`, un recurso o el JDK desde `init`, `jloop test` lo dice y sale con código
3 ("run `jloop init` again"). Nunca se ejecuta con datos viejos.

**D15. En la fase 1, `jloop test` es `jloop test --all`.** — *superada: la fase 2 ya elige*
La selección es de la fase 2, y lanzar de más es el lado seguro. `jloop why` responde que aún no
existe (código 3).

**D16. Formatos de salida que la spec no fijaba.**
- No compila: `COMPILE ERROR N errors in main|test sources (1.8s)` y cada error tal como lo imprime
  `javac` (máximo 5 líneas: mensaje, línea de código, `^`, símbolo, ubicación).
- JVM muerta: `ERROR the test JVM exited with code 1 before the tests finished`, qué test se estaba
  ejecutando y cuántos acabaron antes.
- Cabecera de un fallo: `Clase.metodo:línea`. La línea es la del propio test en la traza; las
  líneas `at` son los marcos del proyecto por encima de ella. Los tests parametrizados llevan el
  número de invocación (`roundsHalfEven[3]`) y las clases `@Nested` su nombre binario
  (`LoanCalculatorTest$TotalInterest`). Si la excepción envuelve otra, se añade `caused by` con la
  causa raíz.
- Colores solo en terminal y sin `NO_COLOR`.
- Los errores de uso de la CLI salen con código 3: clap usa el 2, que aquí significa "no compila".

**D17. `javac` en inglés.**
Esta máquina está en `es_ES`. jloop llama a `javac` con `-J-Duser.language=en -J-Duser.country=US`
para poder leer los diagnósticos. No cambia nada de la compilación.

**D18. Recursos.**
`init` copia de `target/classes` y `target/test-classes` todo lo que no es `.class` (los recursos ya
filtrados por Maven) a `.jloop/resources/`. En cada ejecución se copian a la carpeta de salida nueva
*antes* de `javac`, para que lo que generen los procesadores de anotaciones quede por encima.
Limitación conocida: si un procesador generó un archivo en `target/classes` (por ejemplo un
`META-INF/services`) y luego se borra la clase que lo provocaba, la copia vieja seguiría ahí. Se
revisará si aparece un caso real.

**D19. Bloqueo con `File::lock` de la biblioteca estándar.**
Estable desde Rust 1.89, sin dependencias nuevas. El sistema operativo lo libera si el proceso
muere. Si otro comando lo tiene, se espera con un aviso en stderr. Por eso `rust-version = 1.89`.

**D20. Módulos fuera de la estructura de la spec.**
`init.rs`, `test.rs` (las dos órdenes) y `jdk.rs` (encontrar el JDK). `classfile.rs` y `graph.rs`
llegan en la fase 2. `state.json` ya guarda el hash de cada `.class` y los tests pendientes, que
necesitará la fase 2.

**D21. Test de extremo a extremo.**
`tests/sample.rs` copia el fixture a `target/tmp/` y prueba `init`, verde, tests rotos (comparando
con lo que falla en Maven), error de compilación, JVM muerta (y que el estado no cambia), que
`target/` no se toca, `pom.xml` cambiado y `clean`. Necesita JDK y Maven: sin ellos falla con una
pista, salvo con `JLOOP_SKIP_JAVA_TESTS=1`. Tarda ~1 minuto en esta máquina.

**Nota sobre tiempos.** En esta máquina el editor tiene la CPU muy cargada (carga media ~30 en dos
núcleos) y los tiempos varían mucho entre ejecuciones. No se sacan conclusiones de velocidad hasta
la fase 3.

## 2026-12-07 · Fase 2

**D22. Lector de `.class` mínimo.**
`classfile.rs` lee la constant pool, la clase, la superclase y las interfaces, y nada más (ni
campos, ni métodos, ni atributos). Si un `.class` no se entiende (etiqueta desconocida, archivo
truncado), esa ejecución lanza todos los tests y lo dice en el log: nunca se adivina.

**D23. Cómo se encuentran los nombres en los textos Utf8.**
Cada texto se corta en palabras hechas de caracteres de identificador, `/`, `.` y `$`. Cada palabra
se prueba tal cual, sin la `L` inicial (descriptores como `Lcom/x/B;`) y con los puntos cambiados por
barras (`Class.forName("com.x.B")`). Solo cuentan nombres de clases del propio proyecto, y nunca un
nombre simple suelto (`"B"`): así se evitan falsos enlaces con cadenas de texto normales.

**D24. Qué guarda el estado.**
`state.json` (formato 2): el hash de cada `.class`, el grafo nuevo, las clases de `src/main`, los
tests pendientes (por clase de test) y cuántos tests tiene cada clase de test. Con eso sale el "12 of
2000 tests" sin ejecutar los 2000. El grafo guardado es el nuevo; la unión con el anterior se hace al
elegir, que es cuando hace falta para encontrar clases borradas. `last-run.json` guarda por qué se
eligió cada test, para `jloop why`.

**D25. Tests de Spring.**
Una clase de test usa el contexto de Spring si ella, o cualquier clase de `src/test` a la que llega
por el grafo (su superclase, una anotación propia, una clase de ayuda), menciona
`org/springframework/test/context/`, `org/springframework/boot/test/context/` u
`org/springframework/boot/test/autoconfigure/`. Así se cubren `@SpringJUnitConfig`,
`@ContextConfiguration`, `@SpringBootTest`, los `@WebMvcTest` y compañía, por herencia o por
anotación propia. Sobra más que falta: es el lado seguro. El resumen cuenta los tests que se
ejecutaron *solo* por esta regla: `incl. 3 Spring tests`.

**D26. `jloop why` explica la última ejecución.**
No calcula qué pasaría ahora: cuenta por qué se eligió (o no) cada clase de test en el último
`jloop test`, que es la pregunta que surge al leer un resultado. Acepta el nombre completo o el simple;
si el simple es ambiguo, lo dice. El formato está en el README ("Why did that test run?"): una
frase con el motivo y, si llegó a una clase cambiada, el camino `XTest -> A -> B (changed)`; si no se
ejecutó, la lista de clases cambiadas.

**D27. El fallback a Maven.**
- Si cambian `pom.xml`, `.mvn/`, un recurso o el JDK: `mvn -X clean test`. Se imprime
  `FALLBACK mvn test: <motivo>` y debajo el resumen de siempre, sacado de los XML de Surefire
  (fallos con la misma cabecera y las mismas líneas `at`). Si Maven no compila, los errores salen de
  su log con el mismo formato que los de jloop (código 2). Cualquier otro fallo de Maven, código 3.
- Si Maven pasa, se rehace todo lo que aprendió `init` (opciones de javac, classpath, recursos,
  launcher, qué no se puede reproducir) desde ese mismo log, jloop compila el código y esa
  compilación es la nueva línea base. No se repite la comparación con Surefire de D12: habría que
  ejecutar todos los tests otra vez.
- Si Maven falla, no se toca nada, y la siguiente ejecución vuelve a Maven hasta que pase. Si se
  deshace el cambio (por ejemplo, se restaura el recurso), las huellas vuelven a coincidir y jloop
  sigue por su cuenta desde su última línea base buena.
- `-X clean` porque, si no, Maven podría no recompilar y no imprimir las opciones (ver D8). Además
  así los informes de Surefire son todos nuevos.

**D28. Proyectos "solo Maven".**
Ahora que existe el fallback, `jloop test` ejecuta `mvn test` (sin `-X` ni `clean`) y da el mismo
resumen. Solo se leen los informes de Surefire escritos durante esa ejecución, para no mezclar
resultados viejos. `init` ya sí añade el bloque a CLAUDE.md/AGENTS.md en estos proyectos.

**D29. Fixtures y tests de la fase 2.**
- `tests/fixtures/sample` crece con un caso para cada regla: una interfaz `RateSource` cuya
  implementación se carga con `ServiceLoader` (el test solo conoce la interfaz), una constante
  `LoanLimits.MAX_MONTHS` que javac copia dentro de `LoanCalculator`, una clase anidada
  `LoanCalculator.Rates` y una clase `Fees` que un test carga por nombre (`Class.forName`), para el
  caso de la clase borrada. Ahora tiene 18 tests.
- `tests/fixtures/spring`: Spring Framework 6.2.19 sin Boot (`spring-context` + `spring-test`), para
  que sea pequeño. Tres tests de Spring (directo, por superclase y por anotación propia), un test
  normal y un `@Component` (`AuditLog`) que no nombra nadie.
- `tests/selection.rs` y `tests/spring.rs`: un `#[test]` por cada caso de la spec, sobre un único
  proyecto inicializado por archivo (un `init` cada uno) y con un mutex para que no se pisen. Cada
  cambio se deshace al terminar aunque el test falle. Toda la batería tarda unos 5 minutos en esta
  máquina, casi todo en Maven.

**O1. Observación: la herencia en los dos sentidos selecciona de más.**
La regla de la spec (si B extiende o implementa S, S depende de B) hace que, cuando muchas clases
comparten una superclase o interfaz, cambiar una de ellas lance los tests de todas. Un caso típico:
si todos los tests heredan de un `AbstractIntegrationTest`, cambiar un test lanza todos sus
hermanos. No da falsos verdes, solo cuesta tiempo. Se medirá en la fase 3 (el porcentaje de tests
lanzados) antes de pensar en afinarlo.

**O2. Observación: clases que se llaman `*Test` pero no son tests.**
Como Surefire, jloop considera candidatas las clases abstractas y las anotaciones cuyo nombre
coincide con los patrones (en el fixture de Spring, `AbstractSpringTest` y `SpringContextTest`).
JUnit no encuentra tests en ellas, así que no cuentan en el resumen. Sí aparecen en el log y en
`jloop why`.
