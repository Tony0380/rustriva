"use strict";

const copy = {
    en: {
        blank: "New tab", placeholder: "Enter a web address", resume: "Open saved page",
        addressBar: "Address bar", startAddress: "Web address", savedAddress: "Saved address. Press Enter to open.",
        tabs: "Tabs", position: (index, count) => `Tab ${index} of ${count}`,
        missingName: "Enter a workspace name.",
        save: "Save all workspaces and tab addresses on this device", name: "Workspace name",
        saved: "Workspaces saved", saveError: "Unable to save these workspaces",
        error: "Action unavailable. Check the address or workspace.",
        language: "Switch to Italian", create: "Create", cancel: "Cancel",
    },
    it: {
        blank: "Nuova scheda", placeholder: "Inserisci un indirizzo web", resume: "Apri pagina salvata",
        addressBar: "Barra degli indirizzi", startAddress: "Indirizzo web",
        savedAddress: "Indirizzo salvato. Premi Invio per aprire la pagina.",
        tabs: "Schede", position: (index, count) => `Scheda ${index} di ${count}`,
        missingName: "Inserisci un nome per l’area di lavoro.",
        save: "Salva tutte le aree di lavoro e gli indirizzi delle schede su questo dispositivo",
        name: "Nome dell’area di lavoro", saved: "Aree di lavoro salvate",
        saveError: "Impossibile salvare le aree di lavoro",
        error: "Azione non disponibile. Controlla l’indirizzo o l’area di lavoro.",
        language: "Passa all’inglese", create: "Crea", cancel: "Annulla",
    },
};
