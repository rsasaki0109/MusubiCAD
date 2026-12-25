// MCAD-P15-018. Form state only; the backend names, reserves and writes the document.
const createNewPartControls = ({invoke, save, context, load, setBusy, setStatus}) => {
  const control = id => document.getElementById("new-part-" + id);
  let working = false;
  function close() { control("form").hidden = true; }
  async function createAt(path, name) {
    if (context().busy) { setStatus("Finish the current edit before creating a part."); return; }
    let created; setBusy(true);
    try { created = await invoke("create_empty_part_cmd", {path, name}); }
    catch (error) { setStatus(`Part not created: ${error}`); return; }
    finally { setBusy(false); }
    close();
    await load(created.created);
    if (context().path !== created.created) return;
    setStatus(`Created ${created.name}. Add a sketch to begin.`);
    const sketchName = document.getElementById("sketch-new-name"); sketchName.focus(); sketchName.select();
  }
  control("btn").addEventListener("click", () => {
    control("form").hidden = !control("form").hidden;
    if (!control("form").hidden) { control("name").focus(); control("name").select(); }
  });
  control("cancel").addEventListener("click", close);
  control("form").addEventListener("keydown", event => { if (event.key === "Escape") close(); });
  control("form").addEventListener("submit", async event => {
    event.preventDefault(); if (working) return;
    const name = control("name").value.trim(); working = true;
    try {
      const path = await save({title: "Create new part", defaultPath: `${name.replace(/[\\/:*?"<>|]+/g, "_") || "part"}.ocad.d`});
      if (path) await createAt(path, name);
    } catch (error) { setStatus(`Error: ${error}`); }
    finally { working = false; }
  });
  return {createAt};
};
