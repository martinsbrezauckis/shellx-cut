import type { ReactNode } from 'react'
import { Button, Tabs } from '../../ds/controls'
import { EmptyState } from '../../ds/feedback'
import { Select, TextField } from '../../ds/inputs'
import { List, Row } from '../../ds/containers'
import { SETTINGS_CATEGORIES, searchSettings, settingsCategoryDomId, type SettingsCategoryId } from './settingsModel'
import './settings-shell.css'

interface SettingsShellProps {
  active: SettingsCategoryId
  onActive: (category: SettingsCategoryId) => void
  query: string
  onQuery: (query: string) => void
  children: ReactNode
}

const TAB_BASE = 'cut-settings-tabs'

/** The inside of the Settings drawer: the search field, the category rail (a
 *  vertical Tabs, or a Select at narrow width) and the page of the category.
 *  The drawer's own header (title, Re-scan, Close) is drawn by `EnvironmentPanel`. */
export default function SettingsShell({ active, onActive, query, onQuery, children }: SettingsShellProps) {
  const results = searchSettings(query)
  const choose = (category: SettingsCategoryId) => {
    onActive(category)
    onQuery('')
  }

  return (
    <>
      <div className="settings-search-wrap">
        <TextField
          variant="search"
          label="Find a setting"
          value={query}
          placeholder="Search settings"
          data-cut-settings-search
          clearProps={{ ...({ 'data-cut-settings-search-clear-field': '' } as Record<string, string>) }}
          onChange={(event) => onQuery(event.currentTarget.value)}
          onClear={() => onQuery('')}
        />
      </div>

      <div className="settings-layout">
        <div className="settings-category-select-wrap">
          <Select
            label="Settings category"
            inline
            value={active}
            data-cut-settings-category-select
            options={SETTINGS_CATEGORIES.map((category) => ({ value: category.id, label: category.label }))}
            onChange={(value) => choose(value as SettingsCategoryId)}
          />
        </div>
        <nav className="settings-nav" aria-label="Settings categories" data-cut-settings-categories>
          <Tabs
            variant="vertical"
            label="Settings categories"
            idBase={TAB_BASE}
            value={active}
            onChange={(value) => choose(value as SettingsCategoryId)}
            tabs={SETTINGS_CATEGORIES.map((category) => ({
              value: category.id,
              label: category.label,
              props: { id: settingsCategoryDomId(category.id), 'data-cut-settings-category': category.id, 'aria-current': active === category.id ? 'page' : undefined },
            }))}
          />
        </nav>

        <main
          className="settings-body"
          id={`${TAB_BASE}-panel-${active}`}
          data-cut-settings-body={active}
          aria-labelledby={settingsCategoryDomId(active)}
          tabIndex={-1}
        >
          {query.trim() ? (
            <section className="settings-search-results" aria-labelledby="settings-search-results-title">
              <h3 id="settings-search-results-title">Search results</h3>
              <p>{results.length} {results.length === 1 ? 'destination' : 'destinations'} for “{query.trim()}”</p>
              {results.length > 0 ? (
                <List label="Matching settings destinations" selection="none" className="settings-search-result-list">
                  {results.map(({ category, matched }) => (
                    <Row
                      key={category.id}
                      rowKey={category.id}
                      primary={category.label}
                      secondary={category.description}
                      onActivate={() => choose(category.id)}
                      data-cut-settings-search-result={category.id}
                    >
                      {matched !== category.label && matched !== category.description ? <small>Matches “{matched}”</small> : null}
                    </Row>
                  ))}
                </List>
              ) : (
                <EmptyState
                  form="rail"
                  variant="no-content"
                  text={`Nothing in Settings matches “${query.trim()}”.`}
                  data-cut-settings-empty-search
                  action={<Button data-cut-action="settings-search-clear" data-cut-settings-search-clear onClick={() => onQuery('')}>Clear search</Button>}
                />
              )}
            </section>
          ) : children}
        </main>
      </div>
    </>
  )
}
