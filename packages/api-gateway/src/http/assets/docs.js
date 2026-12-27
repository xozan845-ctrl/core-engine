(function () {
  "use strict";

  var estado = document.getElementById("estado");
  var buscar = document.getElementById("buscar");
  var contenedor = document.getElementById("operaciones");
  var etiquetas = document.getElementById("etiquetas");
  var operaciones = [];
  var etiquetaActiva = "Todas";

  function crear(nombre, clase, texto) {
    var nodo = document.createElement(nombre);
    if (clase) {
      nodo.className = clase;
    }
    if (texto !== undefined && texto !== null) {
      nodo.textContent = String(texto);
    }
    return nodo;
  }

  function normalizar(texto) {
    return String(texto || "")
      .toLowerCase()
      .normalize("NFD")
      .replace(/[\u0300-\u036f]/g, "");
  }

  function crearOperacion(operacion) {
    var detalles = crear("details", "operacion");
    var resumen = crear("summary");
    resumen.append(
      crear("span", "metodo metodo-" + operacion.metodo.toLowerCase(), operacion.metodo),
      crear("span", "ruta", operacion.ruta)
    );
    if (operacion.resumen) {
      resumen.append(crear("span", "resumen", operacion.resumen));
    }
    detalles.append(resumen);

    var cuerpo = crear("div", "detalle");
    if (operacion.descripcion) {
      cuerpo.append(crear("p", "", operacion.descripcion));
    }
    if (operacion.parametros.length > 0) {
      cuerpo.append(crear("p", "", "Parámetros"));
      var lista = crear("ul");
      operacion.parametros.forEach(function (parametro) {
        var item = crear("li");
        item.append(
          crear("code", "", parametro.nombre),
          document.createTextNode(
            " (" + parametro.ubicacion + ", " + parametro.requerido + "): " + parametro.descripcion
          )
        );
        lista.append(item);
      });
      cuerpo.append(lista);
    }
    if (operacion.respuestas.length > 0) {
      cuerpo.append(crear("p", "", "Respuestas"));
      var respuestas = crear("ul");
      operacion.respuestas.forEach(function (respuesta) {
        respuestas.append(
          crear("li", "", respuesta.codigo + (respuesta.descripcion ? ": " + respuesta.descripcion : ""))
        );
      });
      cuerpo.append(respuestas);
    }
    if (!operacion.descripcion && operacion.parametros.length === 0 && operacion.respuestas.length === 0) {
      cuerpo.append(crear("p", "", "Sin detalle adicional en el contrato."));
    }
    detalles.append(cuerpo);
    return detalles;
  }

  function render() {
    var filtro = normalizar(buscar.value);
    var visibles = operaciones.filter(function (operacion) {
      if (etiquetaActiva !== "Todas" && operacion.etiqueta !== etiquetaActiva) {
        return false;
      }
      if (!filtro) {
        return true;
      }
      return normalizar(
        operacion.metodo + " " + operacion.ruta + " " + operacion.resumen + " " + operacion.descripcion
      ).indexOf(filtro) !== -1;
    });
    contenedor.replaceChildren();
    visibles.forEach(function (operacion) {
      contenedor.append(crearOperacion(operacion));
    });
    estado.textContent = visibles.length + " de " + operaciones.length + " operaciones";
  }

  function pintarEtiquetas(nombres) {
    etiquetas.replaceChildren();
    ["Todas"].concat(nombres).forEach(function (nombre) {
      var boton = crear("button", "etiqueta" + (nombre === etiquetaActiva ? " activa" : ""), nombre);
      boton.type = "button";
      boton.addEventListener("click", function () {
        etiquetaActiva = nombre;
        etiquetas.querySelectorAll(".etiqueta").forEach(function (otro) {
          otro.classList.toggle("activa", otro.textContent === nombre);
        });
        render();
      });
      etiquetas.append(boton);
    });
  }

  function cargarSpec() {
    var embebido = document.getElementById("openapi-embebido");
    if (embebido && embebido.textContent) {
      try {
        return Promise.resolve(JSON.parse(embebido.textContent));
      } catch (error) {
        return Promise.reject(new Error("OpenAPI embebido invalido: " + error.message));
      }
    }
    return fetch("/docs-json", { headers: { Accept: "application/json" } }).then(function (respuesta) {
      if (!respuesta.ok) {
        throw new Error("HTTP " + respuesta.status);
      }
      return respuesta.json();
    });
  }

  function cargar() {
    cargarSpec()
      .then(function (spec) {
        var titulo = spec && spec.info && spec.info.title;
        if (titulo) {
          document.title = titulo + " · Core Engine";
        }
        var paths = (spec && spec.paths) || {};
        var nombresEtiquetas = new Set();
        Object.keys(paths)
          .sort()
          .forEach(function (ruta) {
            var metodos = paths[ruta] || {};
            Object.keys(metodos).forEach(function (metodo) {
              if (["get", "post", "put", "patch", "delete", "head", "options"].indexOf(metodo) === -1) {
                return;
              }
              var operacion = metodos[metodo] || {};
              var etiqueta = Array.isArray(operacion.tags) && operacion.tags.length ? operacion.tags[0] : "General";
              nombresEtiquetas.add(etiqueta);
              var parametros = Array.isArray(operacion.parameters)
                ? operacion.parameters.map(function (parametro) {
                    return {
                      nombre: parametro.name || "?",
                      ubicacion: parametro.in || "?",
                      requerido: parametro.required ? "requerido" : "opcional",
                      descripcion: parametro.description || "",
                    };
                  })
                : [];
              var respuestas = operacion.responses
                ? Object.keys(operacion.responses).map(function (codigo) {
                    var respuesta = operacion.responses[codigo] || {};
                    return { codigo: codigo, descripcion: respuesta.description || "" };
                  })
                : [];
              operaciones.push({
                metodo: metodo.toUpperCase(),
                ruta: ruta,
                etiqueta: etiqueta,
                resumen: operacion.summary || "",
                descripcion: operacion.description || "",
                parametros: parametros,
                respuestas: respuestas,
              });
            });
          });
        pintarEtiquetas(Array.from(nombresEtiquetas).sort());
        render();
      })
      .catch(function (error) {
        estado.textContent = "No se pudo cargar /docs-json: " + error.message;
      });
  }

  buscar.addEventListener("input", render);
  cargar();
})();
