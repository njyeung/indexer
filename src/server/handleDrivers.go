package main

import (
	"net/http"
)

// GET /api/drivers: the drivers the indexer loaded, in config order.
func (a *api) handleDrivers(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, a.cfg.Drivers)
}
